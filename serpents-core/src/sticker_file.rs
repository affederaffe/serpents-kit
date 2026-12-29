//! What a sticker's file says about itself: sticker apps (and WhatsApp) write
//! the pack it belongs to into the WebP's EXIF part, as JSON.

/// The pack a sticker belongs to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct StickerPackOf {
    #[serde(rename = "sticker-pack-id")]
    pub id: String,
    #[serde(rename = "sticker-pack-name")]
    pub name: String,
    #[serde(rename = "sticker-pack-publisher", default)]
    pub publisher: String,
}

/// The pack a sticker's file (WebP) names, if it names one.
pub fn pack_of(file: &[u8]) -> Option<StickerPackOf> {
    let exif = chunk(file, b"EXIF")?;
    // After the EXIF header, whose one entry is the JSON.
    let json = &exif[exif.iter().position(|b| *b == b'{')?..];
    let pack = serde_json::Deserializer::from_slice(json).into_iter::<StickerPackOf>().next()?.ok()?;
    let pack = StickerPackOf { name: pack.name.trim().to_string(), ..pack };
    (!pack.id.is_empty() && !pack.name.is_empty()).then_some(pack)
}

/// The content of the first chunk `name` of a RIFF file.
fn chunk<'a>(file: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    if !file.starts_with(b"RIFF") {
        return None;
    }
    let mut rest = file.get(12..)?;
    loop {
        let size = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let content = rest.get(8..)?;
        if &rest[..4] == name {
            return content.get(..size);
        }
        // Chunks begin at even positions.
        rest = content.get(size.checked_add(size % 2)?..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn webp(json: &str) -> Vec<u8> {
        let mut file = b"RIFF\0\0\0\0WEBPVP8L\x03\0\0\0abc\0EXIF".to_vec();
        let exif = [b"II*\0\x08\0\0\0\x01\0\x41\x57\x07\0", json.as_bytes()].concat();
        file.extend((exif.len() as u32).to_le_bytes());
        file.extend(exif);
        file
    }

    #[test]
    fn the_pack_named_in_a_sticker() {
        let file = webp(r#"{"sticker-pack-id":"x-1","sticker-pack-name":" Cats ","emojis":["😀"],"is-first-party-sticker":0}"#);
        assert_eq!(pack_of(&file), Some(StickerPackOf { id: "x-1".into(), name: "Cats".into(), publisher: String::new() }));
        assert_eq!(pack_of(&webp(r#"{"sticker-pack-id":"x-1","sticker-pack-name":""}"#)), None);
        assert_eq!(pack_of(&webp(r#"{"is-ai-sticker":1}"#)), None);
        // Cut off, or no sticker at all.
        assert_eq!(pack_of(&file[..file.len() - 9]), None);
        assert_eq!(pack_of(b"RIFF"), None);
        assert_eq!(pack_of(b"\x89PNG"), None);
    }
}
