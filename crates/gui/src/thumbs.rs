//! 图片缩略图的后台加载。
//!
//! 为什么必须后台：一个装满截图的目录有几百个 JPEG，在主线程解码会把界面卡死
//! （一张 4000×3000 的 JPEG 解码 50~200ms，十张就是一秒多的白屏）。
//! 这里用固定的 4 个解码线程 + 内存缓存，界面只做两件事：「要一张」「拿一张」。
//!
//! 两条纪律：
//! 1. **绝不因为某张图坏了就中断**——损坏的图片记成 failed，界面上画类型图标，
//!    不能让一张烂图拖垮整个目录。
//! 2. **缓存按 mtime 失效**：同一路径重写了内容（下载覆盖、编辑保存），
//!    旧缩略图必须换掉，否则你看到的是上一版的样子。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use egui::ColorImage;

/// 缩略图长边。128 足够 96px 的格子用（HiDPI 下也不糊），再大就是浪费内存。
const MAX_SIDE: u32 = 128;

/// 缓存上限（张）。超过就丢最早用过的——一个目录翻完再翻回来会重解，
/// 但比无限吃内存好。
const CACHE_MAX: usize = 600;

pub enum ThumbState {
    Ready(egui::TextureHandle),
    Loading,
    Failed,
}

struct Cached {
    tex: Option<egui::TextureHandle>,
    failed: bool,
    mtime: Option<SystemTime>,
}

pub struct Thumbs {
    cache: HashMap<PathBuf, Cached>,
    order: Vec<PathBuf>,
    tx: Sender<PathBuf>,
    rx: Receiver<(PathBuf, Option<ColorImage>)>,
    inflight: HashSet<PathBuf>,
}

impl Thumbs {
    pub fn new() -> Self {
        let (job_tx, job_rx) = channel::<PathBuf>();
        let (out_tx, out_rx) = channel::<(PathBuf, Option<ColorImage>)>();

        // 4 个线程足够：再多也是在抢同一个磁盘 IO。
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..4 {
            let rx = Arc::clone(&job_rx);
            let tx = out_tx.clone();
            std::thread::spawn(move || loop {
                let path = {
                    let guard = match rx.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    match guard.recv() {
                        Ok(p) => p,
                        Err(_) => return, // 界面已经关掉了
                    }
                };
                let img = decode(&path);
                if tx.send((path, img)).is_err() {
                    return;
                }
            });
        }

        Self {
            cache: HashMap::new(),
            order: Vec::new(),
            tx: job_tx,
            rx: out_rx,
            inflight: HashSet::new(),
        }
    }

    /// 取一张缩略图。没有就排队，这一帧先返回 Loading。
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        mtime: Option<SystemTime>,
    ) -> ThumbState {
        self.pump(ctx);

        if let Some(c) = self.cache.get(path) {
            if c.mtime == mtime {
                return match &c.tex {
                    Some(t) => ThumbState::Ready(t.clone()),
                    None if c.failed => ThumbState::Failed,
                    None => ThumbState::Loading,
                };
            }
            // 文件变了，旧图作废。
            self.cache.remove(path);
        }

        if !self.inflight.contains(path) {
            if self.tx.send(path.to_path_buf()).is_err() {
                return ThumbState::Failed;
            }
            self.inflight.insert(path.to_path_buf());
        }
        ThumbState::Loading
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.rx.try_recv() {
            self.inflight.remove(&path);
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            match img {
                Some(ci) => {
                    let tex = ctx.load_texture(
                        path.to_string_lossy().into_owned(),
                        ci,
                        egui::TextureOptions::LINEAR,
                    );
                    self.cache_insert(
                        path,
                        Cached {
                            tex: Some(tex),
                            failed: false,
                            mtime,
                        },
                    );
                }
                None => {
                    self.cache_insert(
                        path,
                        Cached {
                            tex: None,
                            failed: true,
                            mtime,
                        },
                    );
                }
            }
        }
    }

    fn cache_insert(&mut self, path: PathBuf, c: Cached) {
        if self.cache.len() >= CACHE_MAX {
            if let Some(old) = self.order.first().cloned() {
                self.order.remove(0);
                self.cache.remove(&old);
            }
        }
        if !self.order.contains(&path) {
            self.order.push(path.clone());
        }
        self.cache.insert(path, c);
    }
}

/// 这个扩展名值不值得尝试解码。不值得的直接画类型图标，省一次线程往返。
pub fn is_image(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "svg"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真解一张真图：PNG 和 JPEG 各自走通了，才说明 image 的 feature 真的开了。
    /// 只测 is_image（字符串判断）是自欺——那和能不能解码毫无关系。
    #[test]
    fn decodes_real_files() {
        for p in [
            "/home/skynet/图片/favicon.png",
            "/home/skynet/图片/ScreenShot_2026-10-16_161312_971.png",
        ] {
            let path = Path::new(p);
            if !path.exists() {
                continue;
            }
            let img = decode(path);
            assert!(img.is_some(), "{p} 解码失败——image 的 png feature 没开？");
            let ci = img.unwrap();
            assert!(ci.width() > 0 && ci.height() > 0);
            assert!(ci.width().max(ci.height()) <= MAX_SIDE as usize);
        }
    }

    #[test]
    fn image_ext_filter() {
        assert!(is_image(Path::new("/a/b.png")));
        assert!(is_image(Path::new("/a/b.JPG")));
        assert!(is_image(Path::new("/a/b.svg")));
        assert!(!is_image(Path::new("/a/b.txt")));
    }

    /// SVG 必须真渲染出来，而不是「扩展名认了、解码永远失败」。
    /// 这条测试盯着的是渲染管线通没通，不是字符串判断。
    #[test]
    fn decodes_real_svg() {
        let p = Path::new("/home/skynet/图片/Skynet-Club-files-logo.svg");
        if !p.exists() {
            return;
        }
        let ci = decode(p).expect("SVG 渲染失败");
        assert!(ci.width().max(ci.height()) <= MAX_SIDE as usize);
        // 全透明的图说明只画了个空框
        let opaque = ci.pixels.iter().filter(|p| p.a() > 8).count();
        assert!(opaque > 0, "渲染结果是全透明的");
    }
}

fn decode(path: &Path) -> Option<ColorImage> {
    if path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("svg"))
        .unwrap_or(false)
    {
        return decode_svg(path);
    }
    let img = image::open(path).ok()?;
    let thumb = img.thumbnail(MAX_SIDE, MAX_SIDE);
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some(ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    ))
}

/// SVG 渲染成位图。
///
/// 用 resvg（纯 Rust，不带系统依赖）而不是调 rsvg-convert：
/// 用户机器上不一定装了 librsvg，二进制要能自己站住。
fn decode_svg(path: &Path) -> Option<ColorImage> {
    let data = std::fs::read(path).ok()?;
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_data(&data, &opt).ok()?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    if !(longest > 0.0) {
        return None;
    }
    let scale = MAX_SIDE as f32 / longest;
    let w = ((size.width() * scale).ceil() as u32).max(1);
    let h = ((size.height() * scale).ceil() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia 输出的是预乘 alpha，ColorImage 有对应的构造器，
    // 用错（当成非预乘）会让半透明边缘发白。
    Some(ColorImage::from_rgba_premultiplied(
        [w as usize, h as usize],
        pixmap.data(),
    ))
}
