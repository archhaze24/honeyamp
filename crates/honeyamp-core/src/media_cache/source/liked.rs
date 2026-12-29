//! An index is useful only after a live page supplies the current ordered IDs.
use super::*;
use honeyamp_plugins::source::{Item, StreamMetadata};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_BYTES: usize = 8 << 20;

#[derive(Serialize)]
struct Record<'a> {
    #[serde(flatten)]
    item: &'a Item,
    queue_metadata: Option<std::borrow::Cow<'a, StreamMetadata>>,
}

// Some releases put a web address in the edition suffix. Keep the album
// name without saving the link or discarding every other track.
fn queue_details(row: &Item) -> Option<std::borrow::Cow<'_, StreamMetadata>> {
    let meta = row.queue_metadata.as_deref()?;
    if meta.title.contains("://") || meta.artist.contains("://") {
        return None;
    }
    if !meta.album.contains("://") {
        return Some(std::borrow::Cow::Borrowed(meta));
    }
    let (name, suffix) = meta.album.rsplit_once(" (")?;
    if name.is_empty() || name.contains("://") || !suffix.ends_with(')') {
        return None;
    }
    let mut copy = meta.clone();
    copy.album = name.into();
    Some(std::borrow::Cow::Owned(copy))
}

fn indexable(row: &Item) -> bool {
    row.kind == Kind::Track && row.liked == Some(true) && row.event_context.is_none() && row.radio_cursor.is_none()
}

fn encode(page: &Page) -> Option<Vec<u8>> {
    if !page.liked_collection
        || page.next_cursor.is_some()
        || !page.sections.is_empty()
        || page.items.is_empty()
        || page.items.len() != page.queue_ids.len()
        || page.items.iter().zip(&page.queue_ids).any(|(row, id)| !indexable(row) || &row.id != id)
    {
        return None;
    }
    let rows: Vec<_> = page.items.iter().map(|item| Record { item, queue_metadata: queue_details(item) }).collect();
    let data = serde_json::to_vec(&rows).ok()?;
    (data.len() <= MAX_BYTES && !data.windows(3).any(|s| s == b"://")).then_some(data)
}

fn restore(tab: &str, data: &[u8], ids: &[String]) -> Option<Page> {
    let rows: Vec<Value> = serde_json::from_slice(data).ok()?;
    let request = Request::Browse { tab: tab.into(), cursor: None };
    let mut tracks = HashMap::with_capacity(rows.len());
    let mut result = None;
    let mut iter = rows.into_iter();
    while iter.len() > 0 {
        // Use the same validation as a plugin reply, including queue metadata.
        let mut batch = json!({});
        batch["items"] = Value::Array(iter.by_ref().take(24).collect());
        let Reply::Page(mut page) = request.reply(batch).ok()? else { return None };
        for item in page.items.drain(..) {
            if !indexable(&item)
                || item.playlist_edit.is_some()
                || item.artwork.is_some()
                || item.queue_metadata.as_ref().is_some_and(|m| m.artwork.is_some())
                || tracks.insert(item.id.clone(), item).is_some()
            {
                return None;
            }
        }
        result = Some(page);
    }
    let mut page = result?;
    page.items = ids.iter().map(|id| tracks.remove(id)).collect::<Option<_>>()?;
    Some(*page)
}

impl SourceCache<'_> {
    fn liked_key(&self, tab: &str) -> [u8; 32] {
        key(&[&self.scope, b"liked-v1", self.locale.as_bytes(), tab.as_bytes()])
    }

    pub fn liked_suffix(&self, tab: &str, ids: &[String]) -> Option<Page> {
        if ids.is_empty() {
            return None;
        }
        restore(tab, &self.get(&self.liked_key(tab), MAX_BYTES)?, ids)
    }

    pub fn save_liked(&self, tab: &str, page: &Page) {
        if let Some(data) = encode(page) {
            self.put(&self.liked_key(tab), &data, Duration::from_secs(86400));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liked_index_uses_live_order_and_never_saves_links() {
        let request = Request::Browse { tab: "likes".into(), cursor: None };
        let Reply::Page(mut page) = request
            .reply(json!({"liked_collection":true,"items":[{
                "id":"a","kind":"track","title":"Björk","liked":true,"play":true,"playlist_edit":{"add":true},
                "artwork":"https://example.org/cover",
                "queue_metadata":{"title":"Song","artist":"Björk","album":"Sea","extension":"mp3","duration_ms":1000,
                    "artwork":"https://example.org/album"}
            }]}))
            .unwrap()
        else {
            panic!()
        };
        let row = page.items.pop().unwrap();
        for n in 0..2273 {
            let mut item = row.clone();
            item.id = format!("track:{n}");
            page.queue_ids.push(item.id.clone());
            page.items.push(item);
        }
        page.items.last_mut().unwrap().queue_metadata.as_mut().unwrap().album =
            "Sea (https://example.org/edition)".into();
        let bytes = encode(&page).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("example.org"));
        assert!(!String::from_utf8_lossy(&bytes).contains("playlist_edit"));
        let mut injected: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        injected[0]["playlist_edit"] = json!({"add":true});
        assert!(restore("likes", &serde_json::to_vec(&injected).unwrap(), &page.queue_ids).is_none());
        let mut ids = page.queue_ids.clone();
        ids.reverse();
        ids.remove(4);

        let restored = restore("likes", &bytes, &ids).unwrap();

        assert!(restored.items.iter().map(|row| &row.id).eq(&ids));
        assert_eq!(restored.items[0].queue_metadata.as_ref().unwrap().artist, "Björk");
        assert_eq!(restored.items[0].queue_metadata.as_ref().unwrap().album, "Sea");
        assert!(restore("likes", &bytes, &["new".into()]).is_none());
        assert!(restore("likes", &bytes, &[ids[0].clone(), ids[0].clone()]).is_none());
        page.items[0].radio_cursor = Some("private".into());
        assert!(encode(&page).is_none());
    }
}
