use anyhow::{Context, Result, ensure};
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use pdf_writer::{Content, Filter, Name, Pdf, Rect, Ref};
use pulse_ui::egui::ColorImage;
use serde::Serialize;
use std::{
    fs::File,
    io::{Cursor, Write},
    path::Path,
    sync::{Arc, Mutex},
};

pub const CAPACITY: usize = 6;
pub type Mailbox = Arc<Mutex<Inbox>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Photo,
    Scan,
    Code,
    Ink,
    Signature,
}

impl Kind {
    pub fn from_path(path: &str) -> Option<Self> {
        Some(match path {
            "/photo" => Self::Photo,
            "/scan" => Self::Scan,
            "/code" => Self::Code,
            "/ink" => Self::Ink,
            "/signature" => Self::Signature,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Scan => "Scan",
            Self::Code => "Code",
            Self::Ink => "Live tablet",
            Self::Signature => "Drawing",
        }
    }

    pub fn is_ink(self) -> bool {
        matches!(self, Self::Ink | Self::Signature)
    }

    pub fn limit(self) -> usize {
        if self.is_ink() { 1 << 20 } else { 6 << 20 }
    }
}

#[derive(Clone, Serialize)]
pub struct Reading {
    pub format: String,
    pub text: String,
}

pub struct Picture {
    pub kind: Kind,
    pub preview: Arc<ColorImage>,
    pixels: DynamicImage,
}

pub enum Delivery {
    Picture(Arc<Picture>),
    Code(Reading),
}

#[derive(Clone, Default)]
pub struct Inbox {
    pub captures: Vec<Arc<Picture>>,
    pub tablet: Option<Arc<Picture>>,
    pub code: Option<Reading>,
    pub notice: Option<Kind>,
}

impl Inbox {
    pub fn deliver(&mut self, delivery: Delivery) -> Result<(), &'static str> {
        let kind = match delivery {
            Delivery::Code(reading) => {
                self.code = Some(reading);
                Kind::Code
            }
            Delivery::Picture(picture) => {
                let kind = picture.kind;
                if kind == Kind::Ink {
                    self.tablet = Some(picture);
                } else if self.captures.len() < CAPACITY {
                    self.captures.push(picture);
                } else {
                    return Err("Captures full. Save and remove an image on the PC first.");
                }
                kind
            }
        };
        self.notice = Some(kind);
        Ok(())
    }
}

fn read_code(gray: &GrayImage) -> Result<Reading, &'static str> {
    let detect = |image: &GrayImage| {
        rxing::helpers::detect_in_luma_slice(image, image.width(), image.height(), None)
    };
    let result = detect(gray)
        .or_else(|_| detect(&image::imageops::rotate90(gray)))
        .map_err(|_| "No readable code. Keep a clear margin and try a closer, sharper photo.")?;
    let text = result.getText();
    if text.is_empty() || text.len() > 4096 {
        return Err("This code has no supported text content.");
    }
    Ok(Reading {
        format: format!("{:?}", result.getBarcodeFormat()).replace('_', " "),
        text: text.to_owned(),
    })
}

pub fn decode(kind: Kind, format: ImageFormat, bytes: &[u8]) -> Result<Delivery, &'static str> {
    let mut limits = Limits::default();
    let (w, h) = if kind.is_ink() {
        (1280, 640)
    } else {
        (2400, 2400)
    };
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(64 << 20);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "The image is damaged or exceeds the pixel limit.")?;
    if kind == Kind::Code {
        return read_code(&image.into_luma8()).map(Delivery::Code);
    }
    let pixels = if kind.is_ink() {
        DynamicImage::ImageRgba8(image.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(image.into_rgb8())
    };
    let thumb = if pixels.width() > 1280 || pixels.height() > 900 {
        pixels.thumbnail(1280, 900).into_rgba8()
    } else {
        pixels.to_rgba8()
    };
    let size = [thumb.width() as usize, thumb.height() as usize];
    Ok(Delivery::Picture(Arc::new(Picture {
        kind,
        pixels,
        preview: Arc::new(ColorImage::from_rgba_unmultiplied(size, &thumb)),
    })))
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Export {
    Png,
    Jpeg,
    Pdf,
}

impl Export {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Pdf => "pdf",
        }
    }
}

impl Picture {
    pub fn dimensions(&self) -> String {
        format!("{} × {} px", self.pixels.width(), self.pixels.height())
    }

    fn encode(&self, export: Export) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        if export == Export::Png {
            self.pixels
                .write_to(&mut Cursor::new(&mut data), ImageFormat::Png)?;
        } else {
            ensure!(!self.kind.is_ink(), "Save drawings as transparent PNG.");
            JpegEncoder::new_with_quality(&mut data, 94).encode_image(&self.pixels)?;
            if export == Export::Pdf {
                data = pdf(&data, self.pixels.width(), self.pixels.height());
            }
        }
        Ok(data)
    }

    pub fn save(&self, path: &Path, export: Export) -> Result<()> {
        let data = self.encode(export)?;
        let mut output = File::create_new(path)
            .context("Cannot create the file. Choose a new name in a writable folder.")?;
        output.write_all(&data)?;
        output.flush()?;
        Ok(())
    }
}

fn pdf(jpeg: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut doc = Pdf::new();
    let [root, pages, page, image, stream] = [1, 2, 3, 4, 5].map(Ref::new);
    let name = Name(b"Scan");
    let w = width as f32 * 72.0 / 200.0;
    let h = height as f32 * 72.0 / 200.0;
    doc.catalog(root).pages(pages);
    doc.pages(pages).kids([page]).count(1);
    doc.page(page)
        .parent(pages)
        .media_box(Rect::new(0.0, 0.0, w, h))
        .contents(stream)
        .resources()
        .x_objects()
        .pair(name, image);
    {
        let mut object = doc.image_xobject(image, jpeg);
        object.filter(Filter::DctDecode);
        object.width(width as i32).height(height as i32);
        object.color_space().device_rgb();
        object.bits_per_component(8);
    }
    let mut content = Content::new();
    content.transform([w, 0., 0., h, 0., 0.]).x_object(name);
    doc.stream(stream, &content.finish());
    doc.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Luma, Rgb, RgbImage};

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let page = RgbImage::from_pixel(width, height, Rgb([10, 130, 250]));
        let mut data = Vec::new();
        JpegEncoder::new(&mut data).encode_image(&page).unwrap();
        data
    }

    #[test]
    fn invalid_images_and_full_inbox_cannot_replace_existing_captures() {
        assert!(decode(Kind::Ink, ImageFormat::Png, b"not a PNG").is_err());
        assert!(decode(Kind::Photo, ImageFormat::Jpeg, &jpeg(2401, 4)).is_err());
        let mut inbox = Inbox::default();
        for n in 0..CAPACITY {
            let capture = decode(Kind::Photo, ImageFormat::Jpeg, &jpeg(n as u32 + 20, 30)).unwrap();
            inbox.deliver(capture).unwrap();
        }
        let extra = decode(Kind::Scan, ImageFormat::Jpeg, &jpeg(90, 80)).unwrap();
        assert!(inbox.deliver(extra).is_err());
        assert_eq!(inbox.captures[0].preview.size, [20, 30]);
        assert_eq!(inbox.captures.len(), CAPACITY);
    }

    #[test]
    fn exports_full_resolution_png_and_an_image_bearing_pdf_without_overwriting() {
        let Delivery::Picture(page) =
            decode(Kind::Scan, ImageFormat::Jpeg, &jpeg(1300, 180)).unwrap()
        else {
            panic!("expected scan");
        };
        let path = format!(".portal-{}-export-check.png", std::process::id());
        page.save(Path::new(&path), Export::Png).unwrap();
        let second = page.save(Path::new(&path), Export::Jpeg);
        let png = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(second.is_err());
        let image = image::load_from_memory_with_format(&png, ImageFormat::Png)
            .unwrap()
            .into_rgb8();
        assert_eq!(image.dimensions(), (1300, 180));
        assert!(image[(10, 10)].0[2] > 240);
        let document = page.encode(Export::Pdf).unwrap();
        assert!(document.starts_with(b"%PDF-"));
        let start = document
            .windows(3)
            .position(|p| p == [0xff, 0xd8, 0xff])
            .unwrap();
        let embedded =
            image::load_from_memory_with_format(&document[start..], ImageFormat::Jpeg).unwrap();
        assert_eq!((embedded.width(), embedded.height()), (1300, 180));
    }

    #[test]
    fn reads_a_vertical_ean8_and_rejects_a_blank_frame() {
        // EAN-8 96385074, including guard bars and a quiet zone on each side.
        let modules = concat!(
            "000000000000",
            "101",
            "0001011",
            "0101111",
            "0111101",
            "0110111",
            "01010",
            "1001110",
            "1110010",
            "1000100",
            "1011100",
            "101",
            "000000000000"
        );
        let label = GrayImage::from_fn(120, modules.len() as u32 * 4, |x, y| {
            let dark = (10..110).contains(&x) && modules.as_bytes()[y as usize / 4] == b'1';
            Luma([if dark { 0 } else { 255 }])
        });
        assert_eq!(read_code(&label).unwrap().text, "96385074");
        assert!(read_code(&GrayImage::new(100, 100)).is_err());
    }
}
