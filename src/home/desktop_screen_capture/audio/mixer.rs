//! Pulse sink inputs have independent clocks. Each source is bounded and can
//! underrun without blocking other apps or replaying its last packet.
use super::FRAME;
use std::collections::VecDeque;

pub(super) fn eligible(
    pid: Option<&str>,
    client: u32,
    me: u32,
    own_client: u32,
    target: Option<u32>,
) -> bool {
    let Some(pid) = pid
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u32>().ok())
    else {
        return false;
    };
    pid != 0
        && pid <= i32::MAX as u32
        && pid != me
        && client != u32::MAX
        && own_client != u32::MAX
        && client != own_client
        && target.is_none_or(|wanted| wanted == pid)
}

const LIMIT: usize = 3 * FRAME;

#[derive(Default)]
pub(super) struct Input(VecDeque<f32>);

impl Input {
    pub(super) fn append(&mut self, bytes: Option<&[u8]>, frames: usize) {
        let take = frames.min(LIMIT);
        let drop = (self.0.len() + take).saturating_sub(LIMIT);
        self.0.drain(..drop);
        if let Some(data) = bytes {
            for word in data.rchunks_exact(4).take(take).rev() {
                let x = f32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                self.0
                    .push_back(if x.is_finite() { x.clamp(-1., 1.) } else { 0. });
            }
        } else {
            self.0.resize(self.0.len() + take, 0.);
        }
    }
}

pub(super) fn mix<'a>(inputs: impl Iterator<Item = &'a mut Input>) -> Option<[f32; FRAME]> {
    let mut sum = [0f32; FRAME];
    let mut received = false;
    for input in inputs {
        let n = FRAME.min(input.0.len());
        received |= n > 0;
        for (dst, sample) in sum.iter_mut().zip(input.0.drain(..n)) {
            *dst += sample;
        }
    }
    if !received {
        return None;
    }
    for x in &mut sum {
        *x = x.clamp(-1., 1.);
    }
    Some(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_positive_foreign_pid_and_distinct_client_even_in_display_mode() {
        for unknown in [
            None,
            Some(""),
            Some("0"),
            Some("+7"),
            Some("1x"),
            Some("4294967296"),
            Some("77"),
        ] {
            assert!(!eligible(unknown, 1, 77, 2, None));
        }
        for client in [2, u32::MAX] {
            assert!(!eligible(Some("5"), client, 77, 2, None));
        }
        assert!(eligible(Some("5"), 1, 77, 2, None));
        assert!(eligible(Some("5"), 1, 77, 2, Some(5)));
        assert!(!eligible(Some("5"), 1, 77, 2, Some(6)));
        assert!(!eligible(Some("77"), 1, 77, 2, Some(77)));
    }

    #[test]
    fn stalled_inputs_and_holes_do_not_block_or_repeat() {
        let mut streams = [Input::default(), Input::default(), Input::default()];
        assert!(mix(streams.iter_mut()).is_none());
        streams[0].append(Some(&0.8f32.to_le_bytes().repeat(2 * FRAME)), 2 * FRAME);
        streams[1].append(Some(&0.6f32.to_le_bytes().repeat(100)), 100);
        streams[1].append(None, FRAME - 100);
        let first = mix(streams.iter_mut()).unwrap();
        assert_eq!(&first[..100], &[1.; 100]);
        assert_eq!(&first[100..], &[0.8; FRAME - 100]);
        assert_eq!(mix(streams.iter_mut()).unwrap(), [0.8; FRAME]);
        assert!(mix(streams.iter_mut()).is_none());
    }

    #[test]
    fn slow_consumer_keeps_only_bounded_fresh_audio() {
        let mut input = Input::default();
        input.append(None, usize::MAX);
        input.append(Some(&(-2f32).to_le_bytes().repeat(LIMIT + 1)), LIMIT + 1);
        assert_eq!(input.0.len(), LIMIT);
        assert_eq!(mix(std::iter::once(&mut input)).unwrap(), [-1.; FRAME]);
    }
}
