//! Tables.

use {
    crate::{ItemPainter, shape::pen},
    cva_kicad_board_item::Table,
    cva_kicad_common::{FillType, PcbCoord, Stroke},
    cva_kicad_scene_shape::{Body, Canvas, Vector},
};

impl ItemPainter<'_, '_> {
    /// Draws a table: the text in its cells and the lines between them.
    pub fn table(&self, canvas: &mut Canvas, table: &Table) {
        // Text is on the layer of its own cell, which is that of the table in KiCad's files. Cells
        // that others span have no text of their own.
        for cell in &table.cells {
            if cell.column_span >= 1 && cell.row_span >= 1 {
                self.box_text(canvas, &cell.text_box, cell.text_box.layer);
            }
        }

        let Some(layer) = self.layers.items(table.layer) else { return };
        let rows = table.row_count();
        let columns = usize::try_from(table.column_count).unwrap_or(0);
        if rows == 0 {
            return;
        }

        let line = |canvas: &mut Canvas, stroke: &Stroke<PcbCoord>, from: Vector, to: Vector| {
            let body = Body::Polyline(vec![from, to]);
            self.draw(canvas, layer, (&pen(*stroke), FillType::None), body, None);
        };
        let corners = |canvas: &Canvas, row: usize, column: usize| {
            self.box_corners(canvas, &table.cells[row * columns + column].text_box)
        };

        // The first row has the lines of the border, if it is a header, including those between its
        // columns, even if there are none in the rest of the table.
        let stroke = |row: usize, separators: bool| {
            if row == 0 && table.header_border {
                Some(&table.border_stroke)
            } else {
                separators.then_some(&table.separator_stroke)
            }
        };

        for (index, cell) in table.cells.iter().enumerate().take(rows * columns) {
            let (row, column) = (index / columns, index % columns);
            let ends_at = |start: usize, span: i32| start as i64 + i64::from(span);
            let Some(corners) = corners(canvas, row, column) else { return };

            if column + 1 < columns
                && cell.column_span != 0
                && ends_at(column, cell.column_span) != columns as i64
                && let Some(stroke) = stroke(row, table.column_separators)
            {
                line(canvas, stroke, corners[1], corners[2]);
            }
            if row + 1 < rows
                && cell.row_span != 0
                && ends_at(row, cell.row_span) != rows as i64
                && let Some(stroke) = stroke(row, table.row_separators)
            {
                line(canvas, stroke, corners[2], corners[3]);
            }
        }

        if table.external_border {
            let outer = [(0, 0), (0, columns - 1), (rows - 1, columns - 1), (rows - 1, 0)];
            let outer = [0, 1, 2, 3].map(|corner| {
                let (row, column) = outer[corner];
                corners(canvas, row, column).map(|corners| corners[corner])
            });
            for (from, to) in outer.iter().zip(outer.iter().cycle().skip(1)) {
                if let (Some(from), Some(to)) = (from, to) {
                    line(canvas, &table.border_stroke, *from, *to);
                }
            }
        }
    }
}
