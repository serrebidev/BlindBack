//! The Linux tray icon as a StatusNotifierItem.
//!
//! wx's TaskBarIcon on Linux is a GtkStatusIcon: an XEmbed plug in the
//! notification area. Panels expose that plug to assistive technology
//! as a nameless icon with no action, so a screen-reader user can focus
//! it but cannot press Enter on it or open its context menu from the
//! keyboard; apps that work there (Telegram, Discord) register a
//! StatusNotifierItem, which the panel shows as a named button whose
//! click action sends Activate. This module registers the same
//! protocol through ksni and reports every request over a channel; the
//! app poll drains it and does the window work on the UI thread. When
//! no StatusNotifier host is running, `spawn` returns None and the wx
//! icon stays the tray.

use std::sync::mpsc::{Receiver, Sender};

/// What the tray asked for, drained by the app poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Toggle,
    Exit,
}

pub struct Inner {
    pub running: bool,
    commands: Sender<TrayCommand>,
}

fn in_triangle(x: f32, y: f32, pts: [(f32, f32); 3]) -> bool {
    // Barycentric sign test; pixel centers land well inside or outside.
    let d = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| {
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    let p = (x, y);
    let d1 = d(pts[0], pts[1], p);
    let d2 = d(pts[1], pts[2], p);
    let d3 = d(pts[2], pts[0], p);
    (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0)
}

/// The shipped SVG (assets/blindback.svg) redrawn as ARGB pixels:
/// a blue square with a blue right-pointing triangle, overlapped by
/// a green left-pointing one.
fn pixmap() -> Vec<ksni::Icon> {
    let blue = [255u8, 0x4a, 0x90, 0xd9];
    let green = [255u8, 0x7a, 0xb6, 0x48];
    let right = [(10.0, 3.0), (14.0, 6.0), (10.0, 9.0)];
    let left = [(10.0, 13.0), (6.0, 10.0), (10.0, 7.0)];
    let mut data = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut rgba = [0u8; 4];
            if (1.0..9.0).contains(&px) && (4.0..12.0).contains(&py) {
                rgba = blue;
            }
            if in_triangle(px, py, right) {
                rgba = blue;
            }
            if in_triangle(px, py, left) {
                rgba = green;
            }
            data.extend_from_slice(&rgba);
        }
    }
    vec![ksni::Icon {
        width: 16,
        height: 16,
        data,
    }]
}

impl ksni::Tray for Inner {
    fn id(&self) -> String {
        "blindback".into()
    }

    fn title(&self) -> String {
        "BlindBack".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        pixmap()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: String::new(),
            icon_pixmap: pixmap(),
            title: "BlindBack".into(),
            description: "BlindBack".into(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self.commands.send(TrayCommand::Open);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self.commands.send(TrayCommand::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        fn item(
            label: &'static str,
            command: TrayCommand,
        ) -> ksni::MenuItem<Inner> {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |tray: &mut Inner, _xdg_token| {
                    let _ = tray.commands.send(command);
                }),
                ..Default::default()
            }
            .into()
        }
        vec![
            item("Open BlindBack", TrayCommand::Open),
            item(
                if self.running {
                    "Pause backup"
                } else {
                    "Start backup"
                },
                TrayCommand::Toggle,
            ),
            ksni::MenuItem::Separator,
            item("Exit", TrayCommand::Exit),
        ]
    }
}

/// The live tray: dropping the handle alone does not remove the icon,
/// so `shutdown` is called on exit.
pub struct LinuxTray {
    pub(crate) handle: ksni::blocking::Handle<Inner>,
    pub commands: Receiver<TrayCommand>,
}

#[allow(dead_code)]
impl LinuxTray {
    pub fn shutdown(&self) {
        let _ = self.handle.shutdown();
    }

    pub fn set_running(&self, running: bool) {
        self.handle.update(|tray| tray.running = running);
    }
}

/// Registers the StatusNotifierItem; None when the desktop has no SNI
/// host, leaving the wx tray icon as the fallback.
pub fn spawn(running: bool) -> Option<LinuxTray> {
    use ksni::blocking::TrayMethods as _;
    let (sender, receiver) = std::sync::mpsc::channel();
    let tray = Inner {
        running,
        commands: sender,
    };
    let handle = tray.spawn().ok()?;
    Some(LinuxTray {
        handle,
        commands: receiver,
    })
}
