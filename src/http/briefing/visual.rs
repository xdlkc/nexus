//! Verify the local preview against numbered text and coordinates. The service
//! neither receives an image attachment nor reads files on behalf of a client.
use super::{Answer, AxumPath, Json, ReplyKind, SharedAppState, State, StatusCode, confirm};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::http) struct Submission {
    revision: String,
    review: Review,
    preview: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    page: String,
    width: u32,
    height: u32,
    pins: Vec<Pin>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    x: u32,
    y: u32,
    target: String,
    comment: String,
}

fn field(s: &str, limit: usize) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.chars().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

impl Review {
    // Match the local preview exactly. One line per marker, numbered in order.
    fn message(&self) -> Option<String> {
        let (w, h) = (self.width, self.height);
        if !field(&self.page, 80)
            || !(1..=8192).contains(&w)
            || !(1..=8192).contains(&h)
            || w * h > 16_000_000
            || !(1..=8).contains(&self.pins.len())
        {
            return None;
        }
        let mut text = format!(
            "看图提改 · {}\n原图 {w} × {h} px，坐标从左上角起算。未附截图，请按编号修改并逐项说明验证结果。",
            self.page
        );
        for (i, pin) in self.pins.iter().enumerate() {
            if pin.x >= w || pin.y >= h || !field(&pin.target, 50) || !field(&pin.comment, 240) {
                return None;
            }
            text.push_str(&format!(
                "\n#{}  {}（{}, {}）  {}",
                i + 1,
                pin.target,
                pin.x,
                pin.y,
                pin.comment
            ));
        }
        Some(text)
    }
}

pub(in crate::http) async fn submit(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<Submission>,
) -> (StatusCode, Json<Value>) {
    // If an old console renders a different instruction, require a new preview
    // instead of silently submitting something the operator hasn't seen.
    let Some(answer) = request.review.message().filter(|s| s == &request.preview) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false, "error":"批注内容或坐标无效，请重新核对预览"})),
        );
    };
    confirm(
        &app,
        &id,
        &Answer {
            revision: request.revision,
            answer,
        },
        ReplyKind::VisualReview,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review() -> Review {
        Review {
            page: "导出记录".into(),
            width: 390,
            height: 844,
            pins: vec![
                Pin {
                    x: 0,
                    y: 0,
                    target: "标题".into(),
                    comment: "放大".into(),
                },
                Pin {
                    x: 389,
                    y: 843,
                    target: "重试".into(),
                    comment: "右对齐".into(),
                },
            ],
        }
    }

    #[test]
    fn preserves_pixel_edges_and_order_without_truncating_feedback() {
        let mut r = review();
        assert_eq!(
            r.message().unwrap(),
            "看图提改 · 导出记录\n原图 390 × 844 px，坐标从左上角起算。未附截图，请按编号修改并逐项说明验证结果。\n#1  标题（0, 0）  放大\n#2  重试（389, 843）  右对齐"
        );
        r.page = "🎉".repeat(80);
        r.pins = (0..8)
            .map(|i| Pin {
                x: i,
                y: i,
                target: "钮".repeat(50),
                comment: "🎉".repeat(240),
            })
            .collect();
        assert!(r.message().unwrap().chars().count() < 4000);
        r.pins.push(review().pins.pop().unwrap());
        assert!(r.message().is_none());
        r.pins.clear();
        assert!(r.message().is_none());
    }

    #[test]
    fn rejects_bad_dimensions_coordinates_and_multiline_fields() {
        for (w, h) in [
            (0, 844),
            (390, 0),
            (8193, 844),
            (4001, 4000),
            (u32::MAX, u32::MAX),
            (389, 844),
            (390, 843),
        ] {
            assert!(
                Review {
                    width: w,
                    height: h,
                    ..review()
                }
                .message()
                .is_none()
            );
        }
        for text in [" ", "abc\n#2", "a\0b", "a\u{2028}b", " abc"] {
            assert!(!field(text, 80));
        }
        let mut r = review();
        r.pins[0].comment = "🎉".repeat(241);
        assert!(r.message().is_none());
    }
}
