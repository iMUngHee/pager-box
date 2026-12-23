//! Which pictures a message may show.
//!
//! A sender names a picture by URL. Fetching one would tell its host that the
//! mail was opened, so only files on this machine are read.

use std::fs::File;
use std::io::{Cursor, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};
use gpui_kit::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader};

const MAX_BYTES: u64 = 20 << 20;
/// Bounds what decoding allocates: a small file can claim a huge picture.
const MAX_PIXELS: u64 = 40_000_000;
/// The longest side kept in memory.
const MAX_SIDE: u32 = 4096;

/// Reads the picture `url` names. `local` tells whether the sender is on this
/// machine, because a path from another one names a file there.
pub fn load(url: &str, local: bool) -> Result<Arc<RenderImage>> {
    decode(read(&path_of(url, local)?)?)
}

fn path_of(url: &str, local: bool) -> Result<PathBuf> {
    let url = url::Url::parse(url).context("사진 주소를 읽을 수 없습니다")?;
    if url.scheme() != "file" {
        bail!("인터넷 사진은 자동으로 불러오지 않습니다");
    }
    ensure!(local, "다른 기기에 있는 사진이라 열 수 없습니다");
    url.to_file_path()
        .map_err(|()| anyhow::anyhow!("이 기기의 파일 주소가 아닙니다"))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    // Checked before opening: opening a named pipe would wait for a writer.
    let metadata = path.metadata().context("사진 파일을 찾을 수 없습니다")?;
    ensure!(metadata.is_file(), "사진 파일이 아닙니다");
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .context("사진 파일을 읽을 수 없습니다")?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "사진 파일이 너무 큽니다");
    Ok(bytes)
}

/// Decodes the first frame only. An animation of a few kilobytes can hold
/// gigabytes of frames.
fn decode(bytes: Vec<u8>) -> Result<Arc<RenderImage>> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    match reader.format() {
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif) => {}
        _ => bail!("지원하지 않는 사진 형식입니다"),
    }
    let mut decoder = reader.into_decoder().context("사진이 손상되었습니다")?;
    let (width, height) = decoder.dimensions();
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "사진의 가로세로가 너무 큽니다"
    );
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder).context("사진이 손상되었습니다")?;
    if width.max(height) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    picture.apply_orientation(orientation);

    let mut pixels = picture.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2); // GPUI draws BGRA.
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

#[cfg(test)]
pub mod tests {
    use image::codecs::gif::GifEncoder;
    use image::{Rgba, RgbaImage};

    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let red = RgbaImage::from_pixel(width, height, Rgba([255, 0, 0, 255]));
        let picture = DynamicImage::from(red);
        // JPEG has no transparency.
        let picture = DynamicImage::from(picture.into_rgb8());
        picture.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    /// A PNG that claims `width` x `height` and holds no pixels.
    fn hollow_png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = encoded(1, 1, ImageFormat::Png);
        let mut header = b"IHDR".to_vec();
        header.extend(width.to_be_bytes());
        header.extend(height.to_be_bytes());
        header.extend([8, 2, 0, 0, 0]);
        let crc = crc32(&header);
        bytes[12..29].copy_from_slice(&header);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        bytes
    }

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
            })
        })
    }

    fn file(bytes: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("사진 1.png");
        std::fs::write(&path, bytes).unwrap();
        (dir, url::Url::from_file_path(path).unwrap().into())
    }

    fn refusal(url: &str, local: bool) -> String {
        match load(url, local) {
            Ok(_) => panic!("{url} was opened"),
            Err(error) => error.to_string(),
        }
    }

    fn size(picture: &RenderImage) -> (i32, i32) {
        let size = picture.size(0);
        (size.width.0, size.height.0)
    }

    #[test]
    fn opens_pictures_whatever_their_file_is_called() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ] {
            let (_dir, url) = file(&encoded(8, 6, format));
            let picture = load(&url, true).unwrap();
            assert_eq!(size(&picture), (8, 6), "{format:?}");
            let pixel = &picture.as_bytes(0).unwrap()[..4];
            assert!(
                pixel[0] < 9 && pixel[2] > 245,
                "{format:?} is red: {pixel:?}"
            );
        }
    }

    #[test]
    fn keeps_only_the_first_frame_of_an_animation() {
        let mut bytes = Vec::new();
        let frame = || Frame::new(RgbaImage::new(4, 4));
        GifEncoder::new(&mut bytes)
            .encode_frames((0..50).map(|_| frame()))
            .unwrap();
        let (_dir, url) = file(&bytes);
        assert_eq!(load(&url, true).unwrap().frame_count(), 1);
    }

    #[test]
    fn never_opens_a_path_from_another_machine() {
        let (_dir, url) = file(&encoded(8, 6, ImageFormat::Png));
        assert!(refusal(&url, false).contains("다른 기기"));
    }

    #[test]
    fn never_fetches_from_the_network() {
        for url in ["https://example.com/a.png", "http://127.0.0.1/a.png"] {
            assert!(refusal(url, true).contains("인터넷"), "{url}");
        }
        assert!(refusal("file://server/a.png", true).contains("이 기기"));
    }

    #[test]
    fn refuses_what_is_not_a_picture() {
        let (dir, url) = file(b"plain text, not a picture");
        assert!(refusal(&url, true).contains("형식"));
        let folder = url::Url::from_file_path(dir.path()).unwrap();
        assert!(refusal(folder.as_str(), true).contains("파일이 아닙니다"));
    }

    #[test]
    fn refuses_a_picture_that_would_exhaust_memory() {
        let (_dir, url) = file(&hollow_png(10_000, 4_001));
        assert!(refusal(&url, true).contains("가로세로"));
        // At the limit it goes on to decode, and finds no pixels.
        let (_dir, url) = file(&hollow_png(10_000, 4_000));
        assert!(refusal(&url, true).contains("손상"));
    }

    #[test]
    fn shrinks_a_long_picture() {
        let (_dir, url) = file(&encoded(MAX_SIDE * 2, 10, ImageFormat::Png));
        assert_eq!(size(&load(&url, true).unwrap()), (MAX_SIDE as i32, 5));
        let (_dir, url) = file(&encoded(MAX_SIDE, 10, ImageFormat::Png));
        assert_eq!(size(&load(&url, true).unwrap()), (MAX_SIDE as i32, 10));
    }

    #[test]
    fn refuses_a_file_over_the_size_limit() {
        let mut bytes = encoded(8, 6, ImageFormat::Png);
        bytes.resize(MAX_BYTES as usize, 0);
        let (_dir, url) = file(&bytes);
        assert!(load(&url, true).is_ok());
        bytes.push(0);
        let (_dir, url) = file(&bytes);
        assert!(refusal(&url, true).contains("너무 큽니다"));
    }
}
