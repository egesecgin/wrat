//! The menu-bar item (macOS), tray icon (Windows, Linux): where wrat lives
//! when nothing is showing. One click away from a take, the main window, and
//! quitting.

use crate::viz::Canvas;

/// What the menu can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Toggle,
    System,
    Both,
    Open,
    Stage,
    Quit,
}

const ITEMS: [(&str, &str, Pick); 6] = [
    ("toggle", "Start or stop dictation", Pick::Toggle),
    ("system", "Record system audio", Pick::System),
    ("both", "Record mic + system audio", Pick::Both),
    ("open", "Open wrat", Pick::Open),
    ("stage", "Show as a window", Pick::Stage),
    ("quit", "Quit wrat", Pick::Quit),
];

fn pick(id: &str) -> Option<Pick> {
    ITEMS.iter().find(|(i, ..)| *i == id).map(|(.., p)| *p)
}

/// wrat's mark, the icon's five bars, as straight-alpha RGBA. Black with
/// alpha: macOS tints a template image itself for light and dark menu bars.
fn icon(px: usize, ink: [f32; 3]) -> Vec<u8> {
    let mut c = Canvas::new(px, px);
    let u = px as f32 / 18.0;
    for (i, share) in crate::icon::BARS.into_iter().enumerate() {
        let tall = 14.0 * share;
        let x = (2.0 + i as f32 * 3.0) * u;
        let y = (18.0 - tall) / 2.0 * u;
        c.bar(x, y, x + 2.0 * u, y + tall * u, 1.0 * u, 1.0, |_| ink);
    }
    c.into_rgba()
}

/// Put the item in the menu bar. Call on the main thread, once the event loop
/// runs; keep what it returns alive for as long as the item should stay.
#[cfg(target_os = "macos")]
pub fn install(hint: &str, on: impl Fn(Pick) + Send + Sync + 'static) -> Result<Box<dyn std::any::Any>, String> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};
    let menu = Menu::new();
    for (i, (id, title, _)) in ITEMS.iter().enumerate() {
        if i == 3 || i == 5 {
            menu.append(&PredefinedMenuItem::separator()).map_err(|e| e.to_string())?;
        }
        let title = if i == 0 && !hint.is_empty() { format!("{title}   {hint}") } else { title.to_string() };
        menu.append(&MenuItem::with_id(*id, title, true, None)).map_err(|e| e.to_string())?;
    }
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some(p) = pick(event.id.0.as_str()) {
            on(p);
        }
    }));
    let icon = Icon::from_rgba(icon(36, [0.0, 0.0, 0.0]), 36, 36).map_err(|e| e.to_string())?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("wrat")
        .with_icon(icon)
        .with_icon_as_template(true)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(Box::new(tray))
}

/// Windows and Linux: Rune's own tray. A click opens wrat, the menu does the
/// rest. (Written against Rune's API and type-checked only; macOS is where
/// this app has actually been run.)
#[cfg(not(target_os = "macos"))]
pub fn install(_hint: &str, on: impl Fn(Pick) + Send + Sync + 'static) -> Result<Box<dyn std::any::Any>, String> {
    use rune::tray::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
    let mut menu = Vec::new();
    for (i, (id, title, _)) in ITEMS.iter().enumerate() {
        if i == 3 || i == 5 {
            menu.push(TrayItem::Separator);
        }
        menu.push(TrayItem::action(*id, *title));
    }
    let spec = TraySpec::new("dev.wrat.desk", "wrat", TrayIcon::rgba(32, 32, icon(32, [1.0, 1.0, 1.0]))).tooltip("wrat").menu(menu);
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => on(Pick::Open),
        TrayEvent::Menu(id) => {
            if let Some(p) = pick(&id) {
                on(p);
            }
        }
        _ => {}
    })
    .map_err(|e| e.to_string())?;
    Ok(Box::new(tray))
}
