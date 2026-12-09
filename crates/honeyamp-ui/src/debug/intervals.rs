use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{Duration, Instant, PAUSE, Trace, TraceEvent, WindowId, json_string};

#[derive(Clone, Copy)]
pub(super) struct Work {
    pub(super) source: &'static str,
    pub(super) start: Instant,
    pub(super) end: Instant,
}

#[derive(Default)]
pub(super) struct WorkLog {
    pub(super) spans: Vec<Work>,
    pub(super) dropped: usize,
}

#[derive(Clone, Copy)]
struct Frame {
    start: Instant,
    painted: Option<Instant>,
    refresh: Option<Duration>,
    /// The wait the frame was asked for when all requests held it to a frame rate.
    paced: Option<Duration>,
    callback_at: Option<Instant>,
}

struct MissedFrame {
    previous: Frame,
    current: Frame,
    refresh: Duration,
    /// How long the frame was due after the previous one: the paced wait, never less
    /// than a refresh, or the refresh.
    expected: Duration,
    work: Vec<Work>,
}

#[derive(Default)]
struct Attribution {
    frames: usize,
    spans: usize,
    overlap: Duration,
}

/// Finds all overlaps with the gap after the previous frame's paint. A partial overlap
/// contributes only the part inside the gap. Sources can nest, so totals across sources
/// are not wall-clock occupancy. A frame is missed when it comes later than 1.5 times
/// what it was due after the previous one: a refresh, or the wait a paced animation
/// asked for.
fn missed_frames(frames: &[Frame], work: &[Work]) -> Vec<MissedFrame> {
    let mut next = 0;
    let mut active = Vec::new();
    let mut missed = Vec::new();
    for pair in frames.windows(2) {
        let [previous, current] = [pair[0], pair[1]];
        let Some(refresh) = current.refresh.filter(|refresh| !refresh.is_zero()) else { continue };
        let expected = current.paced.map_or(refresh, |wait| wait.max(refresh));
        if current.start.saturating_duration_since(previous.start) <= expected.mul_f64(1.5) {
            continue;
        }
        let gap_start = previous.painted.unwrap_or(previous.start);
        active.retain(|span: &&Work| span.end > gap_start);
        while let Some(span) = work.get(next).filter(|span| span.start < current.start) {
            if span.end > gap_start {
                active.push(span);
            }
            next += 1;
        }
        let work = active
            .iter()
            .filter_map(|span| {
                let start = span.start.max(gap_start);
                let end = span.end.min(current.start);
                (start < end).then_some(Work { start, end, source: span.source })
            })
            .collect();
        missed.push(MissedFrame { previous, current, refresh, expected, work });
    }
    missed
}

fn attribution(missed: &[MissedFrame]) -> Vec<(&'static str, Attribution)> {
    let mut sources = BTreeMap::<_, Attribution>::new();
    for frame in missed {
        let mut seen = BTreeSet::new();
        for span in &frame.work {
            let entry = sources.entry(span.source).or_default();
            entry.frames += usize::from(seen.insert(span.source));
            entry.spans += 1;
            entry.overlap += span.end.duration_since(span.start);
        }
    }
    let mut sources: Vec<_> = sources.into_iter().collect();
    sources.sort_by(|(_, a), (_, b)| b.frames.cmp(&a.frames).then_with(|| b.overlap.cmp(&a.overlap)));
    sources
}

/// The `frame_intervals` section of a trace. A frame is missed when it starts later than
/// `miss_threshold_refresh_periods` (1.5; the key keeps its name) times `expected_us`
/// after the previous one. `expected_us`, in each missed frame, is how long the frame
/// was due: the display's refresh (`refresh_us`), or, when every animation that asked
/// for it was held to a frame rate (the spectrum at 60 a second), that interval, never
/// less than a refresh. A frame also asked for by an animation on every refresh, or by
/// nothing, is due on the refresh.
pub(super) fn json(
    trace: &Trace,
    names: &HashMap<WindowId, &'static str>,
    work: &[Work],
    dropped_work: usize,
) -> String {
    let mut windows = BTreeMap::<_, Vec<Frame>>::new();
    for event in &trace.events {
        match *event {
            TraceEvent::FrameStart { window, at, refresh, paced, callback_at } => {
                windows.entry(window.as_u64()).or_default().push(Frame {
                    start: at,
                    painted: None,
                    refresh,
                    paced,
                    callback_at,
                });
            }
            TraceEvent::Frame { window, start, end, .. } => {
                if let Some(frame) = windows.get_mut(&window.as_u64()).and_then(|frames| frames.last_mut())
                    && frame.start == start
                {
                    frame.painted = Some(end);
                }
            }
            _ => {}
        }
    }
    let mut work = work.to_vec();
    work.sort_by_key(|span| span.start);
    let us = |duration: Duration| duration.as_secs_f64() * 1e6;
    let ts = |at: Instant| us(at.saturating_duration_since(trace.start));
    let windows: Vec<_> = windows.into_iter().map(|(id, frames)| {
        let missed = missed_frames(&frames, &work);
        let sources = attribution(&missed);
        let unknown = frames.iter().skip(1).filter(|frame| frame.refresh.is_none_or(|refresh| refresh.is_zero())).count();
        let details: Vec<_> = missed.iter().map(|frame| {
            let interval = frame.current.start.duration_since(frame.previous.start);
            let spans: Vec<_> = frame.work.iter().map(|span| format!(
                r#"{{"source":{},"ts_us":{:.1},"overlap_us":{:.1}}}"#,
                json_string(span.source), ts(span.start), us(span.end.duration_since(span.start)),
            )).collect();
            let gap_start = frame.previous.painted.map_or_else(|| "null".to_string(), |at| format!("{:.1}", ts(at)));
            let callback_to_render = frame.current.callback_at.map_or_else(|| "null".to_string(), |at| {
                format!("{:.1}", us(frame.current.start.saturating_duration_since(at)))
            });
            format!(
                r#"{{"frame_ts_us":{:.1},"interval_us":{:.1},"refresh_us":{:.1},"expected_us":{:.1},"after_pause":{},"previous_paint_end_us":{gap_start},"callback_to_render_us":{callback_to_render},"ui_work":[{}]}}"#,
                ts(frame.current.start), us(interval), us(frame.refresh), us(frame.expected), interval > PAUSE, spans.join(",")
            )
        }).collect();
        let table: Vec<_> = sources.iter().map(|(name, entry)| format!(
            r#"{{"source":{},"frames":{},"spans":{},"overlap_us":{:.1}}}"#,
            json_string(name), entry.frames, entry.spans, us(entry.overlap),
        )).collect();
        let name = names.get(&WindowId::from(id)).map_or_else(|| format!("window {id}"), |name| (*name).to_string());
        format!(
            r#"{{"window":{},"intervals":{},"unknown_refresh_intervals":{unknown},"missed_frames":[{}],"what_precedes_missed_frames":[{}]}}"#,
            json_string(&name), frames.len().saturating_sub(1), details.join(","), table.join(",")
        )
    }).collect();
    format!(
        r#"{{"miss_threshold_refresh_periods":1.5,"dropped_events":{},"dropped_ui_spans":{dropped_work},"windows":[{}]}}"#,
        trace.dropped_events,
        windows.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_spans_to_each_missed_gap_and_counts_each_source_once_per_gap() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let frame = |ms, hz_known: bool| Frame {
            start: at(ms),
            painted: Some(at(ms + 2)),
            refresh: hz_known.then_some(Duration::from_millis(6)),
            paced: None,
            callback_at: None,
        };
        let span = |source, start, end| Work { source, start: at(start), end: at(end) };
        let frames = [frame(0, true), frame(9, true), frame(20, true), frame(32, true), frame(50, false)];
        let work = [
            span("before gap", 9, 11),
            span("input", 10, 13),
            span("input", 14, 15),
            span("task", 19, 23),
            span("next frame", 32, 33),
        ];
        let missed = missed_frames(&frames, &work);
        assert_eq!(missed.len(), 2);
        let spans = &missed[0].work;
        assert_eq!(spans.iter().map(|s| s.source).collect::<Vec<_>>(), ["input", "input", "task"]);
        assert_eq!((spans[0].start, spans[2].end), (at(11), at(20)));
        assert_eq!(missed[1].work.len(), 1);
        assert_eq!(missed[1].work[0].start, at(22));
        let table = attribution(&missed);
        assert_eq!(
            (table[0].0, table[0].1.frames, table[0].1.spans, table[0].1.overlap),
            ("task", 2, 2, Duration::from_millis(2))
        );
        assert_eq!(
            (table[1].0, table[1].1.frames, table[1].1.spans, table[1].1.overlap),
            ("input", 1, 2, Duration::from_millis(3))
        );
    }

    #[test]
    fn paced_frames_are_judged_by_their_own_interval() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        // A 180 Hz display and animations held to 60 frames a second.
        let refresh = Some(Duration::from_micros(5_556));
        let pace = Some(Duration::from_micros(16_667));
        let frame = |ms, paced| Frame { start: at(ms), painted: Some(at(ms + 1)), refresh, paced, callback_at: None };
        let frames = [
            frame(0, None),
            frame(17, pace),  // on pace: not missed
            frame(34, pace),  // on pace
            frame(51, None),  // 17 ms after a frame asked for the next refresh: missed
            frame(76, pace),  // 25 ms, not over 1.5 x 16.7: not missed
            frame(110, pace), // 34 ms: missed
        ];
        let missed = missed_frames(&frames, &[]);
        let starts: Vec<_> = missed.iter().map(|m| m.current.start).collect();
        assert_eq!(starts, [at(51), at(110)]);
        assert_eq!(missed[0].expected, Duration::from_micros(5_556));
        assert_eq!(missed[1].expected, Duration::from_micros(16_667));
    }

    #[test]
    fn a_pace_faster_than_the_display_expects_a_refresh() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let frame = |ms| Frame {
            start: at(ms),
            painted: None,
            refresh: Some(Duration::from_millis(33)),
            paced: Some(Duration::from_millis(16)),
            callback_at: None,
        };
        let missed = missed_frames(&[frame(0), frame(40), frame(100)], &[]);
        assert_eq!(missed.len(), 1);
        assert_eq!(missed[0].expected, Duration::from_millis(33));
    }
}
