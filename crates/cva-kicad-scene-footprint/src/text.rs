//! Text and text boxes.

use {
    crate::{
        ItemPainter,
        painter::{add, rotate, scaled, subtract},
        shape::pen,
    },
    cva_kicad_board_item::{Text, TextBox, TextBoxShape},
    cva_kicad_common::{
        Angle, Budget, FillType, Font, HorizontalAlign, Margins, PcbCoord, Stroke, TextEffects,
        TextSize, VerticalAlign,
    },
    cva_kicad_layer::Layer,
    cva_kicad_scene_shape::{
        Body, Canvas, TextArea, Vector, corners, draw_text, polyline, text_bounds, text_style,
    },
    cva_scene::Paint,
    cva_stroke_font::TextStyle,
};

impl ItemPainter<'_, '_> {
    /// Draws text, whether or not it is hidden.
    pub fn text(&self, canvas: &mut Canvas, text: &Text) {
        self.text_at(canvas, text, text.layer, self.at(text.position));
    }

    /// Draws text on a layer and at a position on the board, whatever it says itself.
    pub(crate) fn text_at(&self, canvas: &mut Canvas, text: &Text, layer: Layer, position: Vector) {
        let shown = self.shown(&text.text, layer, canvas.budget());
        let Some(layer) = self.layers.items(layer) else { return };
        let style = self.style(text);
        draw_text(canvas, layer, Paint::Layer, &shown, position, &style);

        if text.knockout && !shown.is_empty() {
            // KiCad's boxes reach this far beyond the text.
            let height = self.effects(&text.effects).font.size.height;
            let margin = f64::from(style.stroke_width) + f64::from(height.iu()) / 9.0;
            let bounds = text_bounds(&shown, &style, false, canvas.budget());
            let [left, top, right, bottom] =
                [bounds.left, bounds.top, bounds.right, bounds.bottom].map(|v| v as f64);
            let corners = [
                [left - margin, top - margin],
                [right + margin, top - margin],
                [right + margin, bottom + margin],
                [left - margin, bottom + margin],
            ];
            let corners = corners.map(|corner| add(position, rotate(corner, style.angle)));
            let width = style.stroke_width.max(0) as u32;
            canvas.stroke(layer, width, Paint::Layer, polyline(&corners, true));
        }
    }

    /// The effects of text in the scale of the footprint, without what is not drawn.
    pub(crate) fn effects(&self, effects: &TextEffects<PcbCoord>) -> TextEffects<PcbCoord> {
        let ([x, y], font) = (self.frame().scale(), &effects.font);
        TextEffects {
            font: Font {
                face: None,
                size: TextSize {
                    width: scaled(font.size.width, x),
                    height: scaled(font.size.height, y),
                },
                thickness: scaled(font.thickness, self.frame().mean_scale()),
                ..*font
            },
            justify: effects.justify,
            hyperlink: None,
        }
    }

    /// The style of text, with its angle on the board.
    pub(crate) fn style(&self, text: &Text) -> TextStyle {
        let mut angle = text.angle.degrees().rem_euclid(360.0);
        if self.footprint.is_some() && text.keep_upright {
            // From -90° (which is not included) to 90°.
            if angle > 270.0 {
                angle -= 360.0;
            } else if angle > 90.0 {
                angle -= 180.0;
            }
        }
        style(&self.effects(&text.effects), Angle(angle))
    }

    /// Draws a text box and its border.
    pub fn text_box(&self, canvas: &mut Canvas, text_box: &TextBox) {
        self.box_text(canvas, text_box, text_box.layer);
        if (text_box.border || text_box.knockout)
            && let Some(layer) = self.layers.items(text_box.layer)
            && let Some(mut points) = self.box_points(canvas, &text_box.shape)
        {
            points.extend(points.first().copied());
            let mut stroke = self.pen(text_box.stroke);
            if stroke.width.iu() <= 0 && text_box.knockout {
                // The area that the text is cut out of has to be seen without a border too.
                let style = style(&self.effects(&text_box.effects), Angle::ZERO);
                stroke = pen(Stroke { width: PcbCoord(style.stroke_width), ..Stroke::default() });
            }
            self.draw(canvas, layer, (&stroke, FillType::None), Body::Polyline(points), None);
        }
    }

    /// Draws the text of a box or table cell.
    pub(crate) fn box_text(&self, canvas: &mut Canvas, text_box: &TextBox, layer: Layer) {
        let Some(scene_layer) = self.layers.items(layer) else { return };
        let shown = self.shown(&text_box.text, layer, canvas.budget());
        let angle = Angle(self.turned(text_box.angle).degrees().rem_euclid(360.0));
        let Some([start, _, end, _]) = self.box_corners(canvas, text_box) else { return };

        // As if the text were not turned. KiCad takes the margins that are above and below for the
        // width of all text that is not horizontal.
        let [start, end] = [start, end].map(|corner| rotate(corner, Angle(-angle.degrees())));
        let size = subtract(end, start);
        let margins = text_box.margins;
        let sides = match angle.degrees() {
            0.0 | 180.0 => margins,
            _ => Margins { left: margins.top, right: margins.bottom, ..margins },
        };
        let mut style = style(&self.effects(&text_box.effects), Angle::ZERO);
        let area = TextArea { corners: [[0.0; 2], size], margins: &sides };
        let wrapped = area.wrap(&shown, &style, canvas.budget());

        let justify = style.justify;
        let margin = |margin: PcbCoord| f64::from(margin.iu());
        // Text is mirrored around where it starts.
        let x = match (justify.horizontal, justify.mirror) {
            (HorizontalAlign::Center, _) => size[0] / 2.0,
            (HorizontalAlign::Left, false) | (HorizontalAlign::Right, true) => margin(margins.left),
            _ => size[0] - margin(margins.right),
        };
        let y = match justify.vertical {
            VerticalAlign::Top => margin(margins.top),
            VerticalAlign::Center => size[1] / 2.0,
            VerticalAlign::Bottom => size[1] - margin(margins.bottom),
        };
        let position = rotate(add(start, [x, y]), angle);
        style.angle = angle;
        draw_text(canvas, scene_layer, Paint::Layer, &wrapped, position, &style);
    }

    /// The corners of a text box, clockwise, from the top left as seen by a reader of its text.
    pub(crate) fn box_corners(&self, canvas: &Canvas, text_box: &TextBox) -> Option<[Vector; 4]> {
        let angle = self.turned(text_box.angle);
        let points = self.box_points(canvas, &text_box.shape)?;
        let points = points.into_iter().map(|point| rotate(point, Angle(-angle.degrees())));
        let area = points.fold(None, |area: Option<[Vector; 2]>, point| {
            let [low, high] = area.unwrap_or([point; 2]);
            Some([corners(low, point)[0], corners(high, point)[1]])
        });
        let [[left, top], [right, bottom]] = area?;
        let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
        Some(corners.map(|corner| rotate(corner, angle)))
    }

    fn box_points(&self, canvas: &Canvas, shape: &TextBoxShape) -> Option<Vec<Vector>> {
        match shape {
            TextBoxShape::Rect { start, end } => {
                let mut others = [*start, *end];
                (others[0].x, others[1].x) = (end.x, start.x);
                Some([*start, others[0], *end, others[1]].map(|point| self.at(point)).into())
            }
            TextBoxShape::Poly(points) => self.frame().outline(canvas, points),
        }
    }
}

/// The style of text on boards, whose width follows from its size if it has none.
pub(crate) fn style(effects: &TextEffects<PcbCoord>, angle: Angle) -> TextStyle {
    text_style(effects, angle, PcbCoord::ZERO)
}

/// The corners of the area around text that is drawn at a position, made larger on each side and
/// then turned around its center.
pub(crate) fn area_around(
    text: &str,
    style: &TextStyle,
    position: Vector,
    inflate: Vector,
    budget: &Budget,
) -> [Vector; 4] {
    let bounds = text_bounds(text, style, false, budget);
    let half = [bounds.width() as f64 / 2.0, bounds.height() as f64 / 2.0];
    let center = add(position, [bounds.left as f64 + half[0], bounds.top as f64 + half[1]]);
    let [x, y] = add(half, inflate);
    [[-x, -y], [-x, y], [x, y], [x, -y]].map(|corner| add(center, rotate(corner, style.angle)))
}
