//! Drawing primitives on top of GDI+. The mechanics were ported from the
//! Desktop Radio project (GPLv3) and trimmed to what the installer needs.

use anyhow::{bail, ensure, Result};
use std::{collections::HashMap, ffi::c_void, ptr::null_mut, result::Result::Ok};
#[cfg(feature = "dev-tools")]
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Graphics::{Gdi::*, GdiPlus::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::SHCreateMemStream,
        WindowsAndMessaging::{DestroyIcon, LoadImageW, IMAGE_ICON},
    },
};

pub type Color = u32;

#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn inset(self, x: f32, y: f32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - 2. * x, self.h - 2. * y)
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn center(self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    fn native(self) -> RectF {
        RectF {
            X: self.x,
            Y: self.y,
            Width: self.w,
            Height: self.h,
        }
    }
}

pub const fn rgb(rgb: u32) -> Color {
    rgb | 0xff000000
}

pub fn with_opacity(color: Color, opacity: f32) -> Color {
    (color & 0x00ffffff) | (((255. * opacity.clamp(0., 1.)).round() as u32) << 24)
}

pub const fn blend(color: Color, over: Color, alpha: u32) -> Color {
    let red = ((((color >> 16) & 255) * alpha + ((over >> 16) & 255) * (255 - alpha)) / 255) << 16;
    let green = ((((color >> 8) & 255) * alpha + ((over >> 8) & 255) * (255 - alpha)) / 255) << 8;
    let blue = ((color & 255) * alpha + (over & 255) * (255 - alpha)) / 255;
    rgb(red | green | blue)
}

pub struct GdiPlus(usize);

impl GdiPlus {
    pub fn start() -> Result<Self> {
        let mut token = 0;
        let options = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        // SAFETY: GdiplusStartup needs a version 1 input block and a place for
        // the token; the token is kept so that Drop can shut GDI+ down only
        // after every Canvas that drew with it has been dropped.
        ensure!(
            unsafe { GdiplusStartup(&mut token, &options, null_mut()) } == 0,
            "Start GDI+"
        );
        Ok(Self(token))
    }
}

impl Drop for GdiPlus {
    fn drop(&mut self) {
        // SAFETY: the token came from a successful GdiplusStartup, and the
        // guard is held by the window, so nothing draws after this.
        unsafe { GdiplusShutdown(self.0) };
    }
}

pub struct BrandIcon(*mut GpBitmap);

impl BrandIcon {
    pub fn load() -> Option<Self> {
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let resource = std::ptr::without_provenance(1);
            let icon = LoadImageW(instance, resource, IMAGE_ICON, 256, 256, 0);
            if icon.is_null() {
                return None;
            }
            let mut bitmap = null_mut();
            let loaded = GdipCreateBitmapFromHICON(icon, &mut bitmap) == 0;
            DestroyIcon(icon);
            (loaded && !bitmap.is_null()).then(|| Self(bitmap))
        }
    }
}

impl Drop for BrandIcon {
    fn drop(&mut self) {
        unsafe { GdipDisposeImage(self.0.cast()) };
    }
}

struct ImageStream(*mut c_void);

#[repr(C)]
struct StreamVTable {
    _query_interface: unsafe extern "system" fn(
        *mut c_void,
        *const windows_sys::core::GUID,
        *mut *mut c_void,
    ) -> i32,
    _add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

impl Drop for ImageStream {
    fn drop(&mut self) {
        unsafe {
            // IStream inherits IUnknown as the first three entries in its vtable.
            let table = *self.0.cast::<*const StreamVTable>();
            ((*table).release)(self.0);
        }
    }
}

pub struct RasterImage(Surface);

impl RasterImage {
    pub fn decode(encoded: &[u8]) -> Result<Self> {
        const PIXEL_FORMAT_32BPP_PARGB: i32 = 11 | (32 << 8) | 0x000e_0000;
        let stream = unsafe { SHCreateMemStream(encoded.as_ptr(), u32::try_from(encoded.len())?) };
        ensure!(!stream.is_null(), "Create artwork stream");
        let stream = ImageStream(stream);
        unsafe {
            let mut decoded = null_mut();
            ensure!(
                GdipCreateBitmapFromStream(stream.0, &mut decoded) == 0 && !decoded.is_null(),
                "Decode artwork"
            );
            let result = (|| {
                let (mut width, mut height) = (0, 0);
                ensure!(
                    GdipGetImageWidth(decoded.cast(), &mut width) == 0
                        && GdipGetImageHeight(decoded.cast(), &mut height) == 0
                        && (1..=4096).contains(&width)
                        && (1..=4096).contains(&height),
                    "Read artwork dimensions"
                );
                let surface = Surface::new(width as i32, height as i32)?;
                let bounds = Rect {
                    X: 0,
                    Y: 0,
                    Width: surface.width,
                    Height: surface.height,
                };
                let mut pixels = BitmapData::default();
                ensure!(
                    GdipBitmapLockBits(
                        decoded,
                        &bounds,
                        ImageLockModeRead as u32,
                        PIXEL_FORMAT_32BPP_PARGB,
                        &mut pixels,
                    ) == 0,
                    "Prepare artwork for compositing"
                );
                let row_size = width as usize * 4;
                let valid = !pixels.Scan0.is_null() && pixels.Stride.unsigned_abs() >= width * 4;
                if valid {
                    for row in 0..height as usize {
                        let source = pixels
                            .Scan0
                            .cast::<u8>()
                            .offset(row as isize * pixels.Stride as isize);
                        std::ptr::copy_nonoverlapping(
                            source,
                            surface.pixels.add(row * row_size),
                            row_size,
                        );
                    }
                }
                let unlocked = GdipBitmapUnlockBits(decoded, &mut pixels) == 0;
                ensure!(valid && unlocked, "Read premultiplied artwork pixels");
                Ok(Self(surface))
            })();
            GdipDisposeImage(decoded.cast());
            result
        }
    }

    pub fn bounds(&self) -> Area {
        Area::new(0., 0., self.0.width as f32, self.0.height as f32)
    }
}

pub struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    pixels: *mut u8,
    old: HGDIOBJ,
    pub width: i32,
    pub height: i32,
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Result<Self> {
        ensure!(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            "Invalid surface resolution"
        );
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            ensure!(!dc.is_null(), "Create memory DC");
            let header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &header, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() || pixels.is_null() {
                DeleteDC(dc);
                bail!("Create DIB surface");
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                bail!("Select DIB surface");
            }
            Ok(Self {
                dc,
                bitmap,
                pixels: pixels.cast(),
                old,
                width,
                height,
            })
        }
    }

    /// Writes the surface to a PNG, for `--screenshot` (the `dev-tools`
    /// feature).
    #[cfg(feature = "dev-tools")]
    pub fn save_png(&self, path: &Path) -> Result<()> {
        const PIXEL_FORMAT_32BPP_RGB: i32 = 0x22009;
        const PNG_ENCODER: windows_sys::core::GUID =
            windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let filename: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut image = null_mut();
        unsafe {
            GdiFlush();
            ensure!(
                GdipCreateBitmapFromScan0(
                    self.width,
                    self.height,
                    self.width * 4,
                    PIXEL_FORMAT_32BPP_RGB,
                    self.pixels,
                    &mut image,
                ) == 0,
                "Create PNG snapshot from the client bitmap"
            );
            let status =
                GdipSaveImageToFile(image.cast(), filename.as_ptr(), &PNG_ENCODER, null_mut());
            GdipDisposeImage(image.cast());
            ensure!(
                status == 0,
                "Write PNG {} (GDI+ status {status})",
                path.display()
            );
        }
        Ok(())
    }

    pub fn blit(&self, dc: HDC) -> bool {
        unsafe { BitBlt(dc, 0, 0, self.width, self.height, self.dc, 0, 0, SRCCOPY) != 0 }
    }

    pub fn dissolve(&mut self, scene: &Self, workspace: &Self, backdrop: Color, progress: f32) {
        assert_eq!((self.width, self.height), (scene.width, scene.height));
        assert_eq!(
            (self.width, self.height),
            (workspace.width, workspace.height)
        );
        let width = self.width as usize;
        let len = width * self.height as usize;
        let (output, scene, workspace) = unsafe {
            GdiFlush();
            (
                std::slice::from_raw_parts_mut(self.pixels.cast::<u32>(), len),
                std::slice::from_raw_parts(scene.pixels.cast::<u32>(), len),
                std::slice::from_raw_parts(workspace.pixels.cast::<u32>(), len),
            )
        };

        let progress = progress.clamp(0., 1.);
        let row_lag = 0.50 / (self.height - 1).max(1) as f32;
        let eased_weight = |value: f32| {
            let t = value.clamp(0., 1.);
            (256. * t * t * (3. - 2. * t)).round() as u32
        };
        // Red and blue occupy separate 16-bit lanes after multiplying by an 8-bit weight.
        const RED_BLUE: u32 = 0x00ff00ff;
        const GREEN: u32 = 0x0000ff00;
        for (row, out) in output.chunks_exact_mut(width).enumerate() {
            let start = row * width;
            let scene = &scene[start..start + width];
            let workspace = &workspace[start..start + width];
            // Darken the photo before the incoming text reaches full contrast.
            let time = progress * 1.50 - row as f32 * row_lag;
            let photo = 256 - eased_weight(time / 0.62);
            let page = eased_weight((time - 0.30) / 0.70).min(256 - photo);
            let matte = 256 - photo - page;
            if photo == 256 {
                out.copy_from_slice(scene);
            } else if page == 256 {
                out.copy_from_slice(workspace);
            } else {
                let matte_red_blue = (backdrop & RED_BLUE) * matte;
                let matte_green = (backdrop & GREEN) * matte;
                for ((pixel, &scene), &workspace) in out.iter_mut().zip(scene).zip(workspace) {
                    let red_blue =
                        (scene & RED_BLUE) * photo + (workspace & RED_BLUE) * page + matte_red_blue;
                    let green = (scene & GREEN) * photo + (workspace & GREEN) * page + matte_green;
                    *pixel = ((red_blue >> 8) & RED_BLUE) | ((green >> 8) & GREEN) | 0xff000000;
                }
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            GdiFlush();
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Canvas {
    graphics: *mut GpGraphics,
    family: *mut GpFontFamily,
    fonts: HashMap<(u8, bool), *mut GpFont>,
    format: *mut GpStringFormat,
    brush: *mut GpSolidFill,
    pen: *mut GpPen,
    path: *mut GpPath,
    scale: f32,
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Canvas {
    pub fn open(dc: HDC, scale: f32) -> Result<Self> {
        let mut canvas = Self {
            graphics: null_mut(),
            family: null_mut(),
            fonts: HashMap::new(),
            format: null_mut(),
            brush: null_mut(),
            pen: null_mut(),
            path: null_mut(),
            scale,
        };
        // SAFETY: every call below writes a fresh handle into a field that is
        // still null. Should one of them fail, the handles already created are
        // closed by Drop as `canvas` unwinds out of the error path.
        unsafe {
            ensure!(
                GdipCreateFromHDC(dc, &mut canvas.graphics) == 0,
                "Create GDI+ graphics"
            );
            let family = crate::http::wide("Segoe UI");
            ensure!(
                GdipCreateFontFamilyFromName(family.as_ptr(), null_mut(), &mut canvas.family) == 0,
                "Load Segoe UI"
            );
            GdipCreateSolidFill(rgb(0xffffff), &mut canvas.brush);
            GdipCreatePen1(rgb(0xffffff), 1., UnitPixel, &mut canvas.pen);
            GdipCreatePath(FillModeWinding, &mut canvas.path);
            GdipCreateStringFormat(
                StringFormatFlagsNoWrap | StringFormatFlagsLineLimit,
                0,
                &mut canvas.format,
            );
            GdipSetStringFormatTrimming(canvas.format, StringTrimmingEllipsisCharacter);
            GdipSetStringFormatLineAlign(canvas.format, StringAlignmentCenter);
            GdipSetTextRenderingHint(canvas.graphics, TextRenderingHintAntiAliasGridFit);
            GdipSetSmoothingMode(canvas.graphics, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(canvas.graphics, PixelOffsetModeHalf);
            GdipSetInterpolationMode(canvas.graphics, InterpolationModeHighQualityBicubic);
            GdipScaleWorldTransform(canvas.graphics, scale, scale, MatrixOrderAppend);
        }
        Ok(canvas)
    }

    pub fn clear(&self, color: Color) {
        unsafe {
            GdipGraphicsClear(self.graphics, color);
        }
    }

    pub fn brand_icon(&self, area: Area, icon: &BrandIcon) {
        unsafe {
            GdipDrawImageRect(self.graphics, icon.0.cast(), area.x, area.y, area.w, area.h);
        }
    }

    pub fn raster(
        &self,
        image: &RasterImage,
        source: Area,
        destination: Area,
        opacity: Option<f32>,
    ) {
        if opacity.is_some_and(|alpha| alpha <= 0.) {
            return;
        }
        let source_x = source.x.round() as i32;
        let source_y = source.y.round() as i32;
        let source_width = source.right().round() as i32 - source_x;
        let source_height = source.bottom().round() as i32 - source_y;
        let x = (destination.x * self.scale).round() as i32;
        let y = (destination.y * self.scale).round() as i32;
        let width = (destination.right() * self.scale).round() as i32 - x;
        let height = (destination.bottom() * self.scale).round() as i32 - y;
        // SAFETY: both DCs stay valid for the blit. A successful GdipGetDC is paired with
        // GdipReleaseDC, and the opaque path restores the stretch mode and brush origin.
        unsafe {
            let mut target = null_mut();
            if GdipGetDC(self.graphics, &mut target) != 0 {
                return;
            }
            if let Some(alpha) = opacity {
                AlphaBlend(
                    target,
                    x,
                    y,
                    width,
                    height,
                    image.0.dc,
                    source_x,
                    source_y,
                    source_width,
                    source_height,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: (alpha.clamp(0., 1.) * 255.).round() as u8,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    },
                );
            } else {
                let previous = SetStretchBltMode(target, HALFTONE);
                let mut origin = windows_sys::Win32::Foundation::POINT::default();
                SetBrushOrgEx(target, 0, 0, &mut origin);
                StretchBlt(
                    target,
                    x,
                    y,
                    width,
                    height,
                    image.0.dc,
                    source_x,
                    source_y,
                    source_width,
                    source_height,
                    SRCCOPY,
                );
                SetStretchBltMode(target, previous);
                SetBrushOrgEx(target, origin.x, origin.y, null_mut());
            }
            GdipReleaseDC(self.graphics, target);
        }
    }

    pub fn glow(&self, area: Area, color: Color) {
        if color >> 24 == 0 {
            return;
        }
        self.ellipse_gradient(area, color, with_opacity(color, 0.));
    }

    pub fn aperture(&self, viewport: Area, opening: Area, veil: Color) {
        if veil >> 24 == 0 {
            return;
        }
        unsafe {
            // Both sides meet at the same shade. Draw the shared edge without antialiasing.
            GdipSetSmoothingMode(self.graphics, SmoothingModeNone);
            GdipResetPath(self.path);
            GdipSetPathFillMode(self.path, FillModeAlternate);
            GdipAddPathRectangle(self.path, viewport.x, viewport.y, viewport.w, viewport.h);
            GdipAddPathEllipse(self.path, opening.x, opening.y, opening.w, opening.h);
            GdipSetSolidFillColor(self.brush, veil);
            GdipFillPath(self.graphics, self.brush.cast(), self.path);
            GdipSetPathFillMode(self.path, FillModeWinding);
        }
        self.ellipse_gradient(opening, with_opacity(veil, 0.), veil);
        unsafe { GdipSetSmoothingMode(self.graphics, SmoothingModeAntiAlias) };
    }

    fn ellipse_gradient(&self, area: Area, center: Color, edge: Color) {
        unsafe {
            GdipResetPath(self.path);
            GdipAddPathEllipse(self.path, area.x, area.y, area.w, area.h);
            let mut gradient = null_mut();
            if GdipCreatePathGradientFromPath(self.path, &mut gradient) == 0 {
                let mut count = 1;
                if GdipSetPathGradientCenterColor(gradient, center) == 0
                    && GdipSetPathGradientSurroundColorsWithCount(gradient, &edge, &mut count) == 0
                {
                    GdipFillPath(self.graphics, gradient.cast(), self.path);
                }
                GdipDeleteBrush(gradient.cast());
            }
        }
    }

    fn path(&self, area: Area, radius: f32) {
        let d = (radius * 2.).min(area.h).min(area.w);
        unsafe {
            GdipResetPath(self.path);
            if d <= 0. {
                GdipAddPathRectangle(self.path, area.x, area.y, area.w, area.h);
                return;
            }
            for (x, y, angle) in [
                (area.x, area.y, 180.),
                (area.right() - d, area.y, 270.),
                (area.right() - d, area.bottom() - d, 0.),
                (area.x, area.bottom() - d, 90.),
            ] {
                GdipAddPathArc(self.path, x, y, d, d, angle, 90.);
            }
            GdipClosePathFigure(self.path);
        }
    }

    pub fn panel(&self, area: Area, radius: f32, color: Color, line: Option<Color>) {
        self.path(area, radius);
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipFillPath(self.graphics, self.brush.cast(), self.path);
            if let Some(line) = line {
                self.pen(line, 1.);
                GdipDrawPath(self.graphics, self.pen, self.path);
            }
        }
    }

    fn fill_gradient_path(&self, bounds: &RectF, top: Color, bottom: Color) {
        unsafe {
            let mut gradient = null_mut();
            if top != bottom
                && GdipCreateLineBrushFromRect(
                    bounds,
                    top,
                    bottom,
                    LinearGradientModeVertical,
                    WrapModeTileFlipXY,
                    &mut gradient,
                ) == 0
            {
                GdipFillPath(self.graphics, gradient.cast(), self.path);
                GdipDeleteBrush(gradient.cast());
            } else {
                GdipSetSolidFillColor(self.brush, bottom);
                GdipFillPath(self.graphics, self.brush.cast(), self.path);
            }
        }
    }

    pub fn gradient_panel(&self, area: Area, radius: f32, top: Color, bottom: Color, edge: Color) {
        self.path(area, radius);
        self.fill_gradient_path(&area.native(), top, bottom);
        self.pen(edge, 1.);
        unsafe { GdipDrawPath(self.graphics, self.pen, self.path) };
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, color: Color) {
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipFillEllipse(
                self.graphics,
                self.brush.cast(),
                x - radius,
                y - radius,
                radius * 2.,
                radius * 2.,
            );
        }
    }

    fn pen(&self, color: Color, width: f32) {
        unsafe {
            GdipSetPenColor(self.pen, color);
            GdipSetPenWidth(self.pen, width);
            GdipSetPenStartCap(self.pen, LineCapRound);
            GdipSetPenEndCap(self.pen, LineCapRound);
        }
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), color: Color, width: f32) {
        self.pen(color, width);
        unsafe {
            GdipDrawLine(self.graphics, self.pen, a.0, a.1, b.0, b.1);
        }
    }

    pub fn arc(
        &self,
        (x, y): (f32, f32),
        radius: f32,
        (start, sweep): (f32, f32),
        color: Color,
        width: f32,
    ) {
        self.pen(color, width);
        unsafe {
            GdipDrawArc(
                self.graphics,
                self.pen,
                x - radius,
                y - radius,
                radius * 2.,
                radius * 2.,
                start,
                sweep,
            );
        }
    }

    fn font(&mut self, size: u8, bold: bool) -> *mut GpFont {
        *self.fonts.entry((size, bold)).or_insert_with(|| {
            let mut font = null_mut();
            unsafe {
                GdipCreateFont(
                    self.family,
                    size as f32,
                    if bold {
                        FontStyleBold
                    } else {
                        FontStyleRegular
                    },
                    UnitPixel,
                    &mut font,
                );
            }
            font
        })
    }

    /// How wide `text` is drawn at `size`, so a caller can pick a size that
    /// fits instead of letting GDI+ cut the string off with an ellipsis.
    /// Returns zero when the measurement itself fails, which every caller
    /// treats as "keep the size you had".
    pub fn text_width(&mut self, text: &str, size: u8, bold: bool) -> f32 {
        if text.is_empty() {
            return 0.;
        }
        // SAFETY: the font is owned by the cache and lives as long as the
        // canvas does, and the measured string outlives the call.
        let font = self.font(size, bold);
        let utf16 = text.encode_utf16().collect::<Vec<_>>();
        // A layout box far wider than the window: the string stays on one
        // line, and the box we get back is the string itself.
        let layout = Area::new(0., 0., 100_000., 1_000.).native();
        let mut bounds = RectF {
            X: 0.,
            Y: 0.,
            Width: 0.,
            Height: 0.,
        };
        let measured = unsafe {
            GdipSetStringFormatAlign(self.format, StringAlignmentNear);
            GdipMeasureString(
                self.graphics,
                utf16.as_ptr(),
                utf16.len() as i32,
                font,
                &layout,
                self.format,
                &mut bounds,
                null_mut(),
                null_mut(),
            )
        };
        // Measuring leaves the rendering settings of the graphics object
        // changed behind our back, so put them back before anything is drawn.
        unsafe {
            GdipSetTextRenderingHint(self.graphics, TextRenderingHintAntiAliasGridFit);
            GdipSetSmoothingMode(self.graphics, SmoothingModeAntiAlias);
        }
        if measured == 0 {
            bounds.Width
        } else {
            0.
        }
    }

    /// The largest size in `12..=size` at which `text` fits `width`, so a
    /// value that grew longer than its box shrinks instead of losing its end.
    pub fn fitting_size(&mut self, text: &str, size: u8, bold: bool, width: f32) -> u8 {
        let mut fitting = size;
        while fitting > 12 && self.text_width(text, fitting, bold) > width {
            fitting -= 1;
        }
        fitting
    }

    pub fn text(
        &mut self,
        area: Area,
        text: &str,
        size: u8,
        bold: bool,
        color: Color,
        align: Align,
    ) {
        if text.is_empty() || area.w <= 0. || area.h <= 0. {
            return;
        }
        let font = self.font(size, bold);
        let text = text.encode_utf16().collect::<Vec<_>>();
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipSetStringFormatAlign(
                self.format,
                match align {
                    Align::Left => StringAlignmentNear,
                    Align::Center => StringAlignmentCenter,
                    Align::Right => StringAlignmentFar,
                },
            );
            GdipDrawString(
                self.graphics,
                text.as_ptr(),
                text.len() as i32,
                font,
                &area.native(),
                self.format,
                self.brush.cast(),
            );
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: GDI+ wants the objects made from a graphics context gone
        // first, and the fonts reference the family, so they are deleted in
        // that order and the graphics object goes last.
        unsafe {
            for (_, font) in self.fonts.drain() {
                if !font.is_null() {
                    GdipDeleteFont(font);
                }
            }
            if !self.family.is_null() {
                GdipDeleteFontFamily(self.family);
            }
            if !self.format.is_null() {
                GdipDeleteStringFormat(self.format);
            }
            if !self.path.is_null() {
                GdipDeletePath(self.path);
            }
            if !self.pen.is_null() {
                GdipDeletePen(self.pen);
            }
            if !self.brush.is_null() {
                GdipDeleteBrush(self.brush.cast());
            }
            if !self.graphics.is_null() {
                GdipDeleteGraphics(self.graphics);
            }
        }
    }
}
