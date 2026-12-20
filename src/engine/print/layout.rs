//! Paper geometry shared by the print preview and the Windows spooler.
//! All lengths and origins are in points, measured from the top left of
//! the physical sheet, including the printer's unprintable margins.
use crate::engine::PageSize;
use crate::i18n::pick;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

pub const PT_PER_MM: f32 = 72.0 / 25.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Size,
    Poster,
    Multiple,
    Booklet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scale {
    Fit,
    Actual,
    #[default]
    Shrink,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    #[default]
    Across,
    AcrossReverse,
    Down,
    DownReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sides {
    #[default]
    Both,
    Front,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub mode: Mode,
    pub scale: Scale,
    pub percent: u16,
    pub center: bool,
    pub auto_rotate: bool,
    pub columns: u8,
    pub rows: u8,
    pub order: Order,
    pub border: bool,
    pub poster_percent: u16,
    pub overlap_mm: u16,
    pub cut_marks: bool,
    pub labels: bool,
    pub large_only: bool,
    pub right_binding: bool,
    pub sides: Sides,
    #[serde(skip)]
    pub first_sheet: u32,
    #[serde(skip)]
    pub last_sheet: Option<u32>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            mode: Mode::Size,
            scale: Scale::Shrink,
            percent: 100,
            center: true,
            auto_rotate: true,
            columns: 2,
            rows: 1,
            order: Order::Across,
            border: false,
            poster_percent: 100,
            overlap_mm: 5,
            cut_marks: false,
            labels: false,
            large_only: false,
            right_binding: false,
            sides: Sides::Both,
            first_sheet: 1,
            last_sheet: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub annotations: bool,
    pub grayscale: bool,
    pub save_ink: bool,
    /// Optional bitmap fallback for drivers that struggle with vector PDF.
    pub image_dpi: Option<u16>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            annotations: true,
            grayscale: false,
            save_ink: false,
            image_dpi: None,
        }
    }
}

impl Appearance {
    pub fn layout_pdf_bitmap_dpi(self) -> Option<f32> {
        self.image_dpi
            .or_else(|| (self.grayscale || self.save_ink).then_some(300))
            .map(f32::from)
    }

    pub fn adjust_rgb(self, rgb: &mut [u8]) {
        if self.grayscale {
            let gray =
                (u32::from(rgb[0]) * 299 + u32::from(rgb[1]) * 587 + u32::from(rgb[2]) * 114 + 500)
                    / 1000;
            rgb.fill(gray as u8);
        }
        if self.save_ink {
            for c in rgb {
                *c += (255 - *c) / 4;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(self) -> f32 {
        self.x + self.width
    }
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    fn inset(self, padding: f32) -> Self {
        Self {
            x: self.x + padding,
            y: self.y + padding,
            width: self.width - 2.0 * padding,
            height: self.height - 2.0 * padding,
        }
    }

    fn cell(self, column: u32, row: u32, columns: u32, rows: u32) -> Self {
        let width = self.width / columns as f32;
        let height = self.height / rows as f32;
        Self {
            x: self.x + width * column as f32,
            y: self.y + height * row as f32,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
    pub printable: Rect,
}

impl Paper {
    /// Keep the complete sheet bitmap bounded for previews and PDF export.
    pub fn bitmap_dimensions(self, scale: f32) -> Option<(u32, u32)> {
        let width = (self.width * scale).round().max(1.0) as u32;
        let height = (self.height * scale).round().max(1.0) as u32;
        (u64::from(width) * u64::from(height) <= 48_000_000).then_some((width, height))
    }

    pub fn a4(landscape: bool) -> Self {
        Self::standard(210.0, 297.0, landscape)
    }

    /// The built-in PDF destination uses 5 mm margins when a driver cannot
    /// report its own printable area.
    pub fn standard(width: f32, height: f32, landscape: bool) -> Self {
        let (width, height) = if landscape {
            (height, width)
        } else {
            (width, height)
        };
        let (width, height) = (width * PT_PER_MM, height * PT_PER_MM);
        Self {
            width,
            height,
            printable: Rect {
                x: 0.0,
                y: 0.0,
                width,
                height,
            }
            .inset(5.0 * PT_PER_MM),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub page: u32,
    /// The entire scaled page. Actual size, poster and custom scale can
    /// extend outside the printable area, so the output must clip it.
    pub bounds: Rect,
    pub clip: Rect,
    pub rotate: bool,
    pub border: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub paper: Paper,
    pub items: Vec<Placement>,
    pub marks: Vec<Rect>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Page {
    index: u32,
    size: PageSize,
}

impl Side {
    pub fn decorations(&self) -> impl Iterator<Item = Rect> + '_ {
        self.marks
            .iter()
            .copied()
            .chain(
                self.items
                    .iter()
                    .filter(|item| item.border)
                    .flat_map(|item| {
                        let b = item.bounds;
                        let t = 0.5_f32.min(b.width).min(b.height);
                        [
                            Rect { height: t, ..b },
                            Rect {
                                y: b.bottom() - t,
                                height: t,
                                ..b
                            },
                            Rect { width: t, ..b },
                            Rect {
                                x: b.right() - t,
                                width: t,
                                ..b
                            },
                        ]
                    }),
            )
    }
}

impl Page {
    fn oriented(self, area: Rect, auto_rotate: bool) -> (bool, f32, f32) {
        let (w, h) = (self.size.width, self.size.height);
        let rotate = auto_rotate
            && (area.width / h).min(area.height / w) > (area.width / w).min(area.height / h);
        if rotate { (true, h, w) } else { (false, w, h) }
    }

    fn place(self, area: Rect, layout: Layout) -> Placement {
        let (rotate, w, h) = self.oriented(area, layout.auto_rotate);
        let fit = (area.width / w).min(area.height / h);
        let scale = match (layout.mode, layout.scale) {
            (Mode::Size, Scale::Actual) => 1.0,
            (Mode::Size, Scale::Shrink) => fit.min(1.0),
            (Mode::Size, Scale::Custom) => f32::from(layout.percent) / 100.0,
            _ => fit,
        };
        let width = w * scale;
        let height = h * scale;
        let center = layout.center || layout.mode != Mode::Size;
        let x = area.x
            + if center {
                (area.width - width) * 0.5
            } else {
                0.0
            };
        let y = area.y
            + if center {
                (area.height - height) * 0.5
            } else {
                0.0
            };
        Placement {
            page: self.index,
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
            clip: area,
            rotate,
            border: layout.mode == Mode::Multiple && layout.border,
        }
    }
}

#[derive(Debug)]
struct Poster {
    end: u32,
    columns: u32,
    rows: u32,
    area: Rect,
    rotate: bool,
    width: f32,
    height: f32,
}

impl Poster {
    fn new(page: Page, layout: Layout, area: Rect, start: u32) -> Result<Self, String> {
        let scale = f32::from(layout.poster_percent) / 100.0;
        let overlap = f32::from(layout.overlap_mm) * PT_PER_MM;
        let (rotate, w, h) = page.oriented(area, layout.auto_rotate);
        if layout.large_only && w * scale <= area.width && h * scale <= area.height {
            return Ok(Self {
                end: start + 1,
                columns: 1,
                rows: 1,
                area,
                rotate,
                width: w * scale,
                height: h * scale,
            });
        }
        let mut area = area.inset(if layout.cut_marks { 10.0 } else { 0.0 });
        if layout.labels {
            area.y += 14.0;
            area.height -= 14.0;
        }
        if area.width <= overlap + 1.0 || area.height <= overlap + 1.0 {
            return Err(pick(
                "重叠区域过大，请减小重叠宽度。",
                "Reduce the tile overlap for this paper.",
            )
            .into());
        }
        let count = |length: f32, available: f32| {
            ((length - overlap - 0.001) / (available - overlap))
                .ceil()
                .max(1.0) as u32
        };
        let columns = count(w * scale, area.width);
        let rows = count(h * scale, area.height);
        let end = columns
            .checked_mul(rows)
            .and_then(|n| start.checked_add(n))
            .filter(|&end| end < i32::MAX as u32)
            .ok_or_else(|| {
                pick(
                    "海报过大，请减小缩放比例。",
                    "Poster too large. Reduce tile scale.",
                )
                .to_owned()
            })?;
        Ok(Self {
            end,
            columns,
            rows,
            area,
            rotate,
            width: w * scale,
            height: h * scale,
        })
    }

    fn tile(&self, side: &mut Side, page: u32, index: u32, layout: Layout) {
        let tile = index - (self.end - self.columns * self.rows);
        let (col, row) = (tile % self.columns, tile / self.columns);
        let overlap = f32::from(layout.overlap_mm) * PT_PER_MM;
        let area = self.area;
        let x = area.x - col as f32 * (area.width - overlap);
        let y = area.y - row as f32 * (area.height - overlap);
        let width = self.width;
        let height = self.height;
        side.items.push(Placement {
            page,
            rotate: self.rotate,
            border: false,
            clip: area,
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
        });
        if layout.large_only && self.columns == 1 && self.rows == 1 {
            return;
        }
        if layout.labels {
            side.label = Some(format!(
                "{}   ({}/{}, {}/{})",
                page + 1,
                col + 1,
                self.columns,
                row + 1,
                self.rows
            ));
        }
        if layout.cut_marks {
            // Half the duplicated strip belongs to each adjoining tile.
            let left = area.x + if col == 0 { 0.0 } else { overlap / 2.0 };
            let right = if col + 1 == self.columns {
                x + width
            } else {
                area.right() - overlap / 2.0
            };
            let top = area.y + if row == 0 { 0.0 } else { overlap / 2.0 };
            let bottom = if row + 1 == self.rows {
                y + height
            } else {
                area.bottom() - overlap / 2.0
            };
            for x in [left, right] {
                for y in [area.y - 8.0, area.bottom() + 2.0] {
                    side.marks.push(Rect {
                        x,
                        y,
                        width: 0.5,
                        height: 6.0,
                    });
                }
            }
            for y in [top, bottom] {
                for x in [area.x - 8.0, area.right() + 2.0] {
                    side.marks.push(Rect {
                        x,
                        y,
                        width: 6.0,
                        height: 0.5,
                    });
                }
            }
        }
    }
}

/// One record per input page. Even a large poster only materializes the
/// placements of the side currently being previewed or printed.
#[derive(Debug)]
pub struct Plan {
    pages: Vec<Page>,
    posters: Vec<Poster>,
    pub paper: Paper,
    pub layout: Layout,
    pub count: u32,
}

impl Plan {
    pub fn new(
        sizes: &[PageSize],
        selected: &[u32],
        paper: Paper,
        layout: Layout,
    ) -> Result<Self, String> {
        if selected.is_empty() {
            return Err(pick("请选择要打印的页面。", "Select pages to print.").into());
        }
        if !(1..=10).contains(&layout.columns)
            || !(1..=10).contains(&layout.rows)
            || !(1..=1000).contains(&layout.percent)
            || !(1..=1000).contains(&layout.poster_percent)
        {
            return Err(pick("请检查行列数或缩放比例。", "Check the grid and scale.").into());
        }
        let area = paper.printable;
        if ![paper.width, paper.height, area.width, area.height]
            .iter()
            .all(|n| n.is_finite() && *n > 0.0)
        {
            return Err(pick("纸张尺寸无效。", "Invalid paper size.").into());
        }
        let mut pages = Vec::with_capacity(selected.len());
        let mut posters = Vec::new();
        let mut count = 0;
        for &index in selected {
            let Some(&size) = sizes.get(index as usize).filter(|s| {
                s.width.is_finite() && s.height.is_finite() && s.width > 0.0 && s.height > 0.0
            }) else {
                return Err(pick("页面尺寸或页码无效。", "Invalid page or page size.").into());
            };
            let page = Page { index, size };
            pages.push(page);
            if layout.mode == Mode::Poster {
                let poster = Poster::new(page, layout, area, count)?;
                count = poster.end;
                posters.push(poster);
            }
        }
        let n = pages.len() as u32;
        count = match layout.mode {
            Mode::Size => n,
            Mode::Multiple => n.div_ceil(u32::from(layout.columns) * u32::from(layout.rows)),
            Mode::Poster => count,
            Mode::Booklet => {
                let sheets = n.div_ceil(4);
                let last = layout.last_sheet.unwrap_or(sheets);
                if layout.first_sheet == 0 || last < layout.first_sheet || last > sheets {
                    return Err(
                        pick("请检查小册子的纸张范围。", "Check the booklet sheet range.").into(),
                    );
                }
                (last - layout.first_sheet + 1) * if layout.sides == Sides::Both { 2 } else { 1 }
            }
        };
        Ok(Self {
            pages,
            posters,
            layout,
            paper,
            count,
        })
    }

    pub fn side(&self, index: u32) -> Option<Side> {
        if index >= self.count {
            return None;
        }
        let mut side = Side {
            paper: self.paper,
            items: Vec::new(),
            marks: Vec::new(),
            label: None,
        };
        let layout = self.layout;
        let area = self.paper.printable;
        match layout.mode {
            Mode::Size => side
                .items
                .push(self.pages[index as usize].place(area, layout)),
            Mode::Multiple => {
                let (cols, rows) = (u32::from(layout.columns), u32::from(layout.rows));
                let per_side = cols * rows;
                let start = index * per_side;
                for i in 0..per_side {
                    let Some(page) = self.pages.get((start + i) as usize) else {
                        break;
                    };
                    let (col, row) = match layout.order {
                        Order::Across => (i % cols, i / cols),
                        Order::AcrossReverse => (cols - 1 - i % cols, i / cols),
                        Order::Down => (i / rows, i % rows),
                        Order::DownReverse => (cols - 1 - i / rows, i % rows),
                    };
                    side.items
                        .push(page.place(area.cell(col, row, cols, rows), layout));
                }
            }
            Mode::Poster => {
                let slot = self.posters.partition_point(|run| run.end <= index);
                self.posters[slot].tile(&mut side, self.pages[slot].index, index, layout);
            }
            Mode::Booklet => {
                let (sheet, back) = match layout.sides {
                    Sides::Both => (index / 2, index % 2 == 1),
                    Sides::Front => (index, false),
                    Sides::Back => (index, true),
                };
                let sheet = (layout.first_sheet - 1 + sheet) as usize;
                let last = self.pages.len().next_multiple_of(4) - 1;
                let low = 2 * sheet + usize::from(back);
                let mut pair = [last - low, low];
                if back ^ layout.right_binding {
                    pair.swap(0, 1);
                }
                for (i, slot) in pair.into_iter().enumerate() {
                    if let Some(page) = self.pages.get(slot) {
                        side.items
                            .push(page.place(area.cell(i as u32, 0, 2, 1), layout));
                    }
                }
            }
        }
        Some(side)
    }
}
