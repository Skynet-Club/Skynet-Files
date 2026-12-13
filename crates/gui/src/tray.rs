//! 系统托盘。点关闭收进托盘，而不是退出。
//!
//! ## 为什么两个平台的做法不一样
//!
//! `tray-icon` 要求「创建托盘的那个线程上必须有事件循环」：
//!
//! - **Windows**：win32 消息循环。winit 在主线程上就有一个，
//!   所以直接在 `App::new` 里建就行。
//! - **Linux**：GTK 事件循环。而 winit 的主线程是 win32/x11/wayland 的循环，
//!   不是 GTK 的——同一个线程上跑不了两套。所以 Linux 上要**单开一条线程**，
//!   在里面 `gtk::init()` + 建托盘 + `gtk::main()`，让托盘活在那条线程上。
//!
//! 菜单事件走 `MenuEvent::receiver()`，那是个全局 channel，
//! 主线程每帧 `try_recv` 就行，不用跨线程传东西。
//!
//! ## 一条硬规矩
//!
//! **托盘没建成，就绝不能把窗口藏起来。**
//! 藏了又没有托盘，用户找不回这个程序——只能去任务管理器杀进程。
//! 所以 `init()` 返回 bool，调用方看这个值决定「点关闭」是收进托盘还是正常关。

/// 托盘那边发生的事。主线程每帧轮询。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    /// 用户点了「显示主窗口」，或者左键点了托盘图标
    Show,
    /// 用户点了「退出」
    Quit,
}

#[cfg(any(windows, target_os = "linux"))]
mod imp {
    use super::TrayCmd;
    use std::sync::OnceLock;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::TrayIconBuilder;

    /// 菜单项的 id，用来区分点了哪一个。
    /// 存成全局的：托盘可能在另一条线程上，而事件回来要在主线程上比对。
    struct Ids {
        show: tray_icon::menu::MenuId,
        quit: tray_icon::menu::MenuId,
    }
    static IDS: OnceLock<Ids> = OnceLock::new();

    /// 托盘事件队列。
    ///
    /// **为什么不是主线程直接 `try_recv`**：窗口一藏起来，egui 就不再稳定地
    /// 被要求重绘了（实测还能跑几帧，但那是靠界面里别的东西碰巧在请求重绘，
    /// 不是机制）。谁也不能保证它一直跑——真停下来的那一刻，托盘菜单里的
    /// 「显示主窗口」就永远没人处理，程序变成「活着但打不开」。
    ///
    /// 所以：一条线程阻塞在 `recv()` 上收事件，收到就塞队列 + 主动
    /// `request_repaint()` 把主循环叫醒。主线程只从队列里取。
    static QUEUE: std::sync::Mutex<Vec<TrayCmd>> = std::sync::Mutex::new(Vec::new());

    /// 收事件那条线程用它唤醒主循环。
    static WAKER: OnceLock<egui::Context> = OnceLock::new();

    /// 起收事件的线程。托盘建成之后调一次。
    fn spawn_reader() {
        std::thread::spawn(|| {
            while let Ok(ev) = MenuEvent::receiver().recv() {
                let cmd = {
                    let Some(ids) = IDS.get() else { continue };
                    if ev.id == ids.show {
                        TrayCmd::Show
                    } else if ev.id == ids.quit {
                        TrayCmd::Quit
                    } else {
                        continue;
                    }
                };
                if let Ok(mut q) = QUEUE.lock() {
                    q.push(cmd);
                }
                // 叫醒主循环。窗口藏着的时候这一下是唯一能让它跑起来的东西。
                if let Some(ctx) = WAKER.get() {
                    ctx.request_repaint();
                }
            }
        });
    }

    fn build() -> Result<(), String> {
        let menu = Menu::new();
        let show = MenuItem::new("显示主窗口", true, None);
        let quit = MenuItem::new("退出", true, None);
        menu.append(&show).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&quit).map_err(|e| e.to_string())?;

        // id 要在建托盘**之前**登记好。反过来的话，托盘已经活了但 IDS 还是空的，
        // 那一小段时间里来的事件会被 reader 当成不认识而丢掉。
        let _ = IDS.set(Ids {
            show: show.id().clone(),
            quit: quit.id().clone(),
        });

        let icon = load_icon()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("天网·文件管理器 · 轻量、快速、键盘优先的双窗格文件管理器")
            .with_icon(icon)
            .build()
            .map_err(|e| format!("建托盘失败：{e}"))?;

        // 把托盘钉在这里：本地变量一 drop，图标就没了。
        // 为什么不存进 static：TrayIcon 不保证 Send/Sync，而它必须活在
        // 建它的那条线程上（Windows 是主线程，Linux 是 GTK 线程）。
        // 反正这东西的寿命就是进程的寿命，没有需要释放的时刻。
        std::mem::forget(tray);
        Ok(())
    }

    /// 应用图标转成托盘要的 RGBA。用嵌进二进制的那张 128px。
    fn load_icon() -> Result<tray_icon::Icon, String> {
        const PNG: &[u8] = include_bytes!("../assets/icon-128.png");
        let dec = png::Decoder::new(PNG);
        let mut reader = dec.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        let rgba = match info.color_type {
            png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
            png::ColorType::Rgb => buf[..info.buffer_size()]
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            _ => return Err(format!("图标格式不支持：{:?}", info.color_type)),
        };
        tray_icon::Icon::from_rgba(rgba, info.width, info.height)
            .map_err(|e| e.to_string())
    }

    /// Windows：winit 主线程上就有 win32 消息循环，直接建。
    #[cfg(windows)]
    pub fn init(ctx: egui::Context) -> bool {
        match build() {
            Ok(()) => {
                let _ = WAKER.set(ctx);
                spawn_reader();
                true
            }
            Err(e) => {
                crate::term::log(&format!("托盘没建成，关闭按钮退回正常关闭：{e}"));
                false
            }
        }
    }

    /// Linux：单开线程跑 GTK 主循环。
    #[cfg(target_os = "linux")]
    pub fn init(ctx: egui::Context) -> bool {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel::<Result<(), String>>();
        std::thread::spawn(move || {
            // 这条线程只干一件事：让 GTK 的循环转起来，托盘活在里面。
            if let Err(e) = gtk::init() {
                let _ = tx.send(Err(format!("gtk init 失败：{e}")));
                return;
            }
            match build() {
                Ok(()) => {
                    let _ = tx.send(Ok(()));
                    // 不返回：gtk::main() 一退，托盘就没了
                    gtk::main();
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            }
        });
        // 等它建好再返回：调用方要靠这个布尔值决定「能不能藏窗口」。
        //
        // 给 10 秒而不是 3 秒：GTK 冷启动要加载一堆模块，机器忙的时候 3 秒
        // 不够。超时的后果不是「界面坏了」，而是**托盘其实建好了、我们却
        // 判定为失败**——用户点 X 直接退出，托盘上白留一个图标（进程退了就
        // 消失，所以只是难看）。放宽等待比事后补救便宜。
        match rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(())) => {
                let _ = WAKER.set(ctx);
                spawn_reader();
                true
            }
            Ok(Err(e)) => {
                crate::term::log(&format!("托盘没建成，关闭按钮退回正常关闭：{e}"));
                false
            }
            Err(_) => {
                crate::term::log("托盘初始化超时（10s），关闭按钮退回正常关闭");
                false
            }
        }
    }

    /// 主线程每帧调一次：把队列里攒下的托盘动作取走。
    pub fn poll() -> Vec<TrayCmd> {
        match QUEUE.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            // 锁中毒了也不该让界面卡住：丢掉这批事件，界面照常响应
            Err(_) => Vec::new(),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::TrayCmd;
    pub fn init(_ctx: egui::Context) -> bool {
        false
    }
    pub fn poll() -> Vec<TrayCmd> {
        Vec::new()
    }
}

pub use imp::{init, poll};
