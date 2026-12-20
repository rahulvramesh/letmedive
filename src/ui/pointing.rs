use crate::agent::worker::main_display;
use crate::mac::{ax::Rect, ear::EarEvent, input};

pub type Position = (f64, f64);

/// Sample before transcription or the agent can move the pointer. Quartz
/// reports display points, even when the captured image is Retina-sized.
pub fn sample(bar: gpui::Bounds<gpui::Pixels>) -> Option<Position> {
    if input::pointer_busy() {
        return None;
    }
    let (x, y) = input::cursor_location()?;
    let p = gpui::point(gpui::px(x as f32), gpui::px(y as f32));
    (!bar.contains(&p)).then_some((x, y))
}

#[derive(Clone, Copy, Default)]
pub struct Gesture {
    pub start: Option<Position>,
    pub end: Option<Position>,
}

impl Gesture {
    /// Snapshot each chunk before the cloud transcriber can reorder replies.
    /// Apple emits partial words instead of a speech-start event.
    pub fn track(&mut self, event: &EarEvent, sample: impl FnOnce() -> Option<Position>) -> Self {
        match event {
            EarEvent::Engine { .. } | EarEvent::Stopped => *self = Self::default(),
            EarEvent::Speech => {
                *self = Self {
                    start: sample(),
                    end: None,
                }
            }
            EarEvent::Partial { .. } | EarEvent::Final { .. } => {
                self.end = sample();
                self.start = self.start.or(self.end);
            }
            EarEvent::Utterance { .. } => self.end = sample(),
            _ => return Self::default(),
        }
        if matches!(
            event,
            EarEvent::Final { .. } | EarEvent::Utterance { partial: false, .. }
        ) {
            std::mem::take(self)
        } else {
            *self
        }
    }

    pub fn annotate(self, text: &mut String) -> Option<Position> {
        self.resolve(text, main_display())
    }

    fn resolve(self, text: &mut String, screen: Rect) -> Option<Position> {
        let lower = text.to_lowercase();
        let mut object = false;
        let mut place = false;
        let mut prev = "";
        for word in lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            match word {
                "this" | "these" | "those" => object = true,
                "that" if !matches!(prev, "know" | "think" | "sure" | "so") => object = true,
                "here" => place = true,
                "there" if !matches!(prev, "is" | "are" | "was" | "were" | "hi" | "hello" | "") => {
                    place = true
                }
                _ => {}
            }
            prev = word;
        }
        if !object && !place && !lower.contains("pointing at") && !lower.contains("under my cursor")
        {
            return None;
        }
        let visible = |&(x, y): &Position| {
            (screen.x..screen.x + screen.w).contains(&x)
                && (screen.y..screen.y + screen.h).contains(&y)
        };
        let at = if place && !object {
            self.end
        } else {
            self.start
        }
        .filter(visible)?;
        let (x, y) = screen.to_grid(at);
        let mut target = at;
        text.push_str(&format!("\n\n(The person pointed at ({x},{y})"));
        if object
            && place
            && let Some(end) = self.end.filter(visible)
            && (end.0 - at.0).hypot(end.1 - at.1) > 12.0
        {
            let (dx, dy) = screen.to_grid(end);
            text.push_str(&format!(", then at ({dx},{dy}) for the destination"));
            target = end;
        }
        text.push_str(" on the 0-1000 grid. Use the screenshot to identify what they mean. Pointing alone does not request a click. If the target is unclear, say so instead of acting.)");
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_keeps_its_own_pointer_after_the_next_phrase_starts() {
        let mut current = Gesture::default();
        let a = Some((315., 440.));
        let b = Some((580., 120.));
        current.track(&EarEvent::Speech, || a);
        let cloud = current.track(
            &EarEvent::Utterance {
                wav: String::new(),
                phrase: 1,
                partial: false,
                k: 0,
            },
            || b,
        );
        current.track(
            &EarEvent::Partial {
                text: "what is".into(),
            },
            || b,
        );
        let apple = current.track(
            &EarEvent::Final {
                text: "what is this".into(),
            },
            || a,
        );
        assert_eq!((cloud.start, cloud.end), (a, b));
        assert_eq!((apple.start, apple.end), (b, a));
        assert!(current.start.is_none());
    }

    #[test]
    fn pointing_uses_the_original_target_and_a_separate_destination() {
        let screen = Rect {
            x: 0.,
            y: 0.,
            w: 1440.,
            h: 900.,
        };
        let gesture = Gesture {
            start: Some((360., 675.)),
            end: Some((1080., 90.)),
        };
        let mut text = String::from("What is THIS?");
        assert_eq!(gesture.resolve(&mut text, screen), gesture.start);
        assert!(text.contains("(250,750)"));
        assert!(!text.contains("(750,100)"));
        let mut drag = String::from("Move this over there");
        assert_eq!(gesture.resolve(&mut drag, screen), gesture.end);
        assert!(drag.contains("(250,750), then at (750,100)"));
        for request in ["Is there a sale?", "Search for thistle", "Open Safari"] {
            let mut text = request.to_owned();
            assert_eq!(gesture.resolve(&mut text, screen), None);
            assert_eq!(text, request);
        }
        let outside = Gesture {
            start: Some((1440., 100.)),
            ..gesture
        };
        assert_eq!(outside.resolve(&mut "Translate this".into(), screen), None);
    }
}
