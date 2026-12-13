//! Trusted providers shipped with the player. Their only input and output is the public guest protocol.
use serde_json::{Value, json};
pub mod lrclib;
pub mod pictures;

pub const LYRICS: &[u8] = include_bytes!("../lrclib.json");
pub const PICTURES: &[u8] = include_bytes!("../pictures.json");

pub fn lyrics_request(input: &[u8]) -> Vec<u8> {
    honeyamp_plugin_sdk::invoke(input, lrclib::handle)
}
pub fn picture_request(input: &[u8]) -> Vec<u8> {
    honeyamp_plugin_sdk::invoke(input, pictures::handle)
}

fn encode(value: &str) -> String {
    const UNRESERVED: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    percent_encoding::utf8_percent_encode(value, UNRESERVED).to_string()
}

fn get(host: &str, path: String, state: Value) -> Value {
    json!({"$call":{"method":"http.get","params":{"host":host,"path":path},"state":state}})
}

fn blob(host: &str, path: String, state: Value) -> Value {
    json!({"$call":{"method":"http.blob","params":{"host":host,"path":path},"state":state}})
}
