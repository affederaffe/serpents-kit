//! Pictures and sounds for the demo, drawn here so that none has to be shipped.

use std::io::Cursor;
use std::path::Path;

use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| (a[i] as f32 * (1.0 - t) + b[i] as f32 * t) as u8)
}

/// A sky with a sun over rows of hills; `seed` makes them different.
pub fn landscape(width: u32, height: u32, seed: u32) -> RgbImage {
    let skies = [([64, 110, 190], [250, 200, 150]), ([30, 40, 90], [230, 120, 110]), ([110, 180, 230], [240, 245, 250]), ([90, 60, 130], [250, 170, 90])];
    let lands = [[40, 90, 70], [70, 60, 100], [60, 120, 60], [120, 80, 50]];
    let (top, low) = skies[seed as usize % skies.len()];
    let land = lands[seed as usize % lands.len()];
    let (w, h) = (width as f32, height as f32);
    let (sun_x, sun_y, sun_r) = (w * (0.25 + 0.13 * (seed % 5) as f32), h * 0.33, h * 0.09);
    RgbImage::from_fn(width, height, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let mut c = mix(top, low, fy / (h * 0.75));
        let from_sun = ((fx - sun_x).powi(2) + (fy - sun_y).powi(2)).sqrt();
        c = mix([255, 244, 214], c, (from_sun - sun_r) / 3.0);
        for row in 0..3 {
            let r = row as f32;
            let wave = (fx / w * (5.0 + 2.0 * r) + seed as f32 * 1.7 + r * 2.1).sin() * 0.06 + (fx / w * 13.0 + r).sin() * 0.02;
            if fy > h * (0.55 + 0.14 * r + wave) {
                c = mix(low, land, 0.45 + 0.27 * r);
            }
        }
        Rgb(c)
    })
}

pub fn jpeg(picture: &RgbImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, ImageFormat::Jpeg).expect("a picture in memory");
    out.into_inner()
}

/// The small preview that comes with a message.
pub fn thumbnail(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let scale = 72.0 / width.max(height) as f32;
    jpeg(&landscape((width as f32 * scale) as u32, (height as f32 * scale) as u32, seed))
}

/// A sticker: a round face on a transparent ground.
pub fn sticker(seed: u32) -> Vec<u8> {
    let colours = [[250, 200, 60], [120, 200, 120], [240, 130, 130], [130, 170, 240], [200, 140, 230], [250, 160, 80]];
    let colour = colours[seed as usize % colours.len()];
    let picture = RgbaImage::from_fn(256, 256, |x, y| {
        let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
        let from = |cx: f32, cy: f32| ((dx - cx).powi(2) + (dy - cy).powi(2)).sqrt();
        let r = from(0.0, 0.0);
        let mouth = (from(0.0, 10.0) - 58.0).abs() < 7.0 && dy > 30.0 - 10.0 * (seed % 3) as f32;
        let eyes = from(-38.0, -28.0) < 13.0 || from(38.0, -28.0) < 13.0;
        match r {
            r if r > 118.0 => Rgba([0, 0, 0, 0]),
            r if r > 108.0 => Rgba([255, 255, 255, 255]),
            _ if mouth || eyes => Rgba([50, 40, 40, 255]),
            _ => Rgba([colour[0], colour[1], colour[2], 255]),
        }
    });
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, ImageFormat::Png).expect("a picture in memory");
    out.into_inner()
}

/// A few soft tones as a WAV file.
pub fn melody(seconds: u32) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let notes = [440.0, 554.4, 659.3, 554.4, 493.9, 587.3, 740.0, 587.3];
    let samples: Vec<u8> = (0..RATE * seconds)
        .flat_map(|i| {
            let t = i as f32 / RATE as f32;
            let in_note = (t * 2.0).fract();
            let loud = (in_note * 20.0).min(1.0) * (1.0 - in_note);
            let wave = (t * notes[(t * 2.0) as usize % notes.len()] * std::f32::consts::TAU).sin();
            ((wave * loud * 6000.0) as i16).to_le_bytes()
        })
        .collect();
    let mut wav = Vec::with_capacity(44 + samples.len());
    wav.extend(b"RIFF");
    wav.extend((36 + samples.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes()); // PCM
    wav.extend(1u16.to_le_bytes()); // mono
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    wav
}

/// The UI's own icons under the demo's name, where GTK looks for them.
pub fn install_icons(dir: &Path, id: &str) -> std::io::Result<()> {
    // Its logo: a plain bubble.
    let logo = r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><path d="M64 14a50 46 0 1 1-26 86L16 110l8-22A50 46 0 0 1 64 14z" fill="#3584e4"/></svg>"##;
    std::fs::create_dir_all(dir.join("hicolor/scalable/apps"))?;
    std::fs::write(dir.join(format!("hicolor/scalable/apps/{id}.svg")), logo)?;
    let dir = dir.join("hicolor/symbolic/apps");
    std::fs::create_dir_all(&dir)?;
    macro_rules! icon {
        ($name:literal) => {
            std::fs::write(
                dir.join(format!("{id}-{}-symbolic.svg", $name)),
                include_bytes!(concat!("../../icons/", $name, "-symbolic.svg")),
            )?
        };
    }
    icon!("megaphone");
    icon!("reaction-add");
    icon!("send");
    icon!("sticker");
    Ok(())
}
