//! A silent panel. Only send pixels when the selection changes.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use honeyamp_plugin_sdk::{panel_frame, run_session};
    use serde_json::json;

    const COLORS: [u16; 4] = [0x04f5, 0x052a, 0x0191, 0xe4c6];
    const WIDTH: usize = 96;
    const HEIGHT: usize = 60;
    let mut selected = 0;
    let mut held = false;
    run_session(move |request| {
        let panel = &request.params["context"]["panel"];
        match request.method.as_str() {
            "action.cancel" => return Ok(json!({})),
            "action.run" => {}
            "action.tick" => {
                let pressed = panel["focused"] == true
                    && panel["keys"].as_array().is_some_and(|keys| keys.iter().any(|key| key == "space"));
                let advance = pressed && !held;
                held = pressed;
                if !advance {
                    return Ok(json!({"next_ms":50}));
                }
                selected = (selected + 1) % COLORS.len();
            }
            _ => return Err("Unknown request.".into()),
        }

        let mut row = Vec::with_capacity(WIDTH * 2);
        for x in 0..WIDTH {
            let stripe = x * COLORS.len() / WIDTH;
            let color = if stripe == selected { 0xffff } else { COLORS[stripe] };
            row.extend_from_slice(&color.to_le_bytes());
        }
        panel_frame(&row.repeat(HEIGHT), &[]).map_err(|error| error.to_string())?;
        Ok(json!({"panel":{"width":WIDTH,"height":HEIGHT},"next_ms":50}))
    })
}

#[cfg(target_arch = "wasm32")]
fn main() {}
