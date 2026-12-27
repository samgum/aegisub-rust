//! Generic DP balanced and greedy line-wrapping algorithm.
//!
//! Faithful port of `libaegisub/include/libaegisub/line_wrap.h`.

use serde::{Deserialize, Serialize};

/// Line-wrapping modes matching ASS `\q` wrap styles plus Aegisub's balanced mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum WrapMode {
    /// Semi-balanced, with the first line guaranteed to be longest if possible (`\q0`).
    BalancedFirstLonger = 0,
    /// Simple greedy matching with breaks as late as possible (`\q1`).
    Greedy = 1,
    /// No line breaking at all (`\q2`).
    None = 2,
    /// Semi-balanced, with the last line guaranteed to be longest if possible (`\q3`).
    BalancedLastLonger = 3,
    /// Balanced, with lines as close to equal in length as possible.
    Balanced = 4,
}

#[inline]
fn waste(width: i64, desired: i64) -> i64 {
    let diff = width - desired;
    diff.saturating_mul(diff)
}

fn get_line_widths(line_starts: &[usize], widths: &[i64]) -> Vec<i64> {
    let mut line_widths = Vec::with_capacity(line_starts.len() + 1);
    let mut start = 0usize;
    for &end in line_starts {
        line_widths.push(widths[start..end].iter().sum());
        start = end;
    }
    line_widths.push(widths[start..].iter().sum());
    line_widths
}

fn unbalance(ret: &mut [usize], widths: &[i64], max_width: i64, wrap_mode: WrapMode) {
    let mut line_widths = get_line_widths(ret, widths);

    let (from_offset, to_offset): (usize, usize) = if wrap_mode == WrapMode::BalancedLastLonger {
        (1, 0)
    } else {
        (0, 1)
    };

    for i in 0..ret.len() {
        while line_widths[i + from_offset] < line_widths[i + to_offset] {
            let idx = ret[i];
            if wrap_mode == WrapMode::BalancedLastLonger {
                if idx == 0 {
                    break;
                }
                let shift_word_width = widths[idx - 1];
                if line_widths[i + from_offset] + shift_word_width > max_width {
                    break;
                }
                line_widths[i + from_offset] += shift_word_width;
                line_widths[i + to_offset] -= shift_word_width;
                ret[i] -= 1;
            } else {
                if idx >= widths.len() {
                    break;
                }
                let shift_word_width = widths[idx];
                if line_widths[i + from_offset] + shift_word_width > max_width {
                    break;
                }
                line_widths[i + from_offset] += shift_word_width;
                line_widths[i + to_offset] -= shift_word_width;
                ret[i] += 1;
            }
        }
    }
}

fn break_greedy(widths: &[i64], max_width: i64) -> Vec<usize> {
    let mut ret = Vec::new();
    let mut cur_line_width = 0i64;
    for (i, &w) in widths.iter().enumerate() {
        if cur_line_width > 0 && w + cur_line_width > max_width {
            ret.push(i);
            cur_line_width = 0;
        }
        cur_line_width += w;
    }
    ret
}

/// Compute indices into `widths` before which line breaks should be inserted.
///
/// Faithful port of `agi::get_wrap_points`.
pub fn wrap_lines(widths: &[i64], max_width: i64, wrap_mode: WrapMode) -> Vec<usize> {
    if wrap_mode == WrapMode::None || widths.len() < 2 {
        return Vec::new();
    }

    let total_width: i64 = widths.iter().sum();
    if total_width <= max_width {
        return Vec::new();
    }

    if wrap_mode == WrapMode::Greedy {
        return break_greedy(widths, max_width);
    }

    let num_words = widths.len();
    let mut optimal_costs = vec![i64::MAX; num_words];
    let mut line_starts = vec![usize::MAX; num_words];

    for end_word in 0..num_words {
        let mut current_line_width = 0i64;
        for start_word in (0..=end_word).rev() {
            current_line_width += widths[start_word];

            if current_line_width > max_width && start_word != end_word {
                break;
            }

            let mut cost = waste(current_line_width, max_width);
            if start_word > 0 {
                cost = cost.saturating_add(optimal_costs[start_word - 1]);
            }

            if cost < optimal_costs[end_word] {
                optimal_costs[end_word] = cost;
                line_starts[end_word] = start_word;
            }
        }
    }

    let mut ret = Vec::new();
    let mut last_word = num_words;
    while last_word > 0 && line_starts[last_word - 1] > 0 {
        last_word -= 1;
        let start = line_starts[last_word];
        ret.push(start);
        last_word = start;
    }
    ret.reverse();

    if wrap_mode != WrapMode::Balanced {
        unbalance(&mut ret, widths, max_width, wrap_mode);
    }

    ret
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_none_and_short() {
        assert!(wrap_lines(&[10, 20, 30], 100, WrapMode::Balanced).is_empty());
        assert!(wrap_lines(&[10, 20, 30], 25, WrapMode::None).is_empty());
        assert!(wrap_lines(&[50], 25, WrapMode::Greedy).is_empty());
    }

    #[test]
    fn wrap_greedy_vs_balanced() {
        // Words: 10, 10, 10, 10 with max_width 25
        // Greedy: [10, 10] | [10, 10] -> break at 2
        assert_eq!(wrap_lines(&[10, 10, 10, 10], 25, WrapMode::Greedy), vec![2]);

        // Words: 10, 10, 10 with max_width 25
        // Greedy: [10, 10] | [10] -> break at 2
        assert_eq!(wrap_lines(&[10, 10, 10], 25, WrapMode::Greedy), vec![2]);
        // BalancedFirstLonger: [10, 10] | [10] -> break at 2
        assert_eq!(
            wrap_lines(&[10, 10, 10], 25, WrapMode::BalancedFirstLonger),
            vec![2]
        );
        // BalancedLastLonger: [10] | [10, 10] -> break at 1
        assert_eq!(
            wrap_lines(&[10, 10, 10], 25, WrapMode::BalancedLastLonger),
            vec![1]
        );
    }

    #[test]
    fn wrap_oversized_single_word() {
        // Single word exceeding max_width still gets its own line
        let pts = wrap_lines(&[5, 50, 5], 20, WrapMode::Balanced);
        assert_eq!(pts, vec![1, 2]);
    }
}
