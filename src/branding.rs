//! Shared pixel-art source for the WRAT monogram. `ui::logo` renders this in
//! the terminal (random gradient every launch); `macapp` rasterizes the same
//! grid to a fixed-color PNG for the macOS app icon. One shape, two outputs.

pub const LOGO_GRID: [&str; 15] = [
    "www.........rrrrrrrrraaaaaattttttttt",
    "www.........rrrrrrrrraaaaaattttttttt",
    "www.........rrrrrrrrraaaaaattttttttt",
    "www...www...rrr...rrraaa......ttt...",
    "www...www...rrr...rrraaa......ttt...",
    "www...www...rrrrrrrrraaa......ttt...",
    "www...www...rrrrrrrrraaa......ttt...",
    "www...www...rrrrrrrrraaa......ttt...",
    "www...www...rrrrrr...aaa......ttt...",
    "www...www...rrrrrr...aaaaaaaaattt...",
    "www...www...rrrrrr...aaaaaaaaattt...",
    "www...www...rrr...rrraaaaaaaaattt...",
    "wwwwwwwwwwwwrrr...rrraaa......ttt...",
    "wwwwwwwwwwwwrrr...rrraaa......ttt...",
    "wwwwwwwwwwwwrrr...rrraaa......ttt...",
];

pub const LOGO_COLS: usize = 36;
pub const LOGO_ROWS: usize = 15;
