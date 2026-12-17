//! Scoring for the Phase 6 usability rounds.
//!
//! Each participant answers the ten System Usability Scale (SUS)
//! statements from 1 (strongly disagree) to 5 (strongly agree). Odd
//! statements are positive, even ones negative; the standard score is
//! 0-100, and 68 is the long-run average across products. The protocol is
//! in `tests/usability/PROTOCOL.md`.

/// The ten standard SUS statements, in order (Brooke, 1986).
pub const STATEMENTS: [&str; 10] = [
    "I think that I would like to use this system frequently.",
    "I found the system unnecessarily complex.",
    "I thought the system was easy to use.",
    "I think that I would need the support of a technical person to be able to use this system.",
    "I found the various functions in this system were well integrated.",
    "I thought there was too much inconsistency in this system.",
    "I would imagine that most people would learn to use this system very quickly.",
    "I found the system very cumbersome to use.",
    "I felt very confident using the system.",
    "I needed to learn a lot of things before I could get going with this system.",
];

/// The average SUS score; Protea's target for each round is above it.
pub const BENCHMARK: f64 = 68.0;

/// One participant's score, or None if an answer is missing or out of range.
pub fn score(answers: &[u8; 10]) -> Option<f64> {
    let mut total = 0u32;
    for (i, &answer) in answers.iter().enumerate() {
        if !(1..=5).contains(&answer) {
            return None;
        }
        total += if i % 2 == 0 {
            u32::from(answer) - 1
        } else {
            5 - u32::from(answer)
        };
    }
    Some(f64::from(total) * 2.5)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoundSummary {
    pub participants: usize,
    pub mean: f64,
    pub lowest: f64,
    pub highest: f64,
    pub above_benchmark: bool,
}

/// Summary of a round; answer sets that are incomplete are left out.
pub fn summarise(round: &[[u8; 10]]) -> Option<RoundSummary> {
    let scores: Vec<f64> = round.iter().filter_map(score).collect();
    if scores.is_empty() {
        return None;
    }
    let mean = scores.iter().sum::<f64>() / scores.len() as f64;
    Some(RoundSummary {
        participants: scores.len(),
        mean,
        lowest: scores.iter().copied().fold(f64::INFINITY, f64::min),
        highest: scores.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        above_benchmark: mean > BENCHMARK,
    })
}

/// Parses one participant per line: ten numbers separated by spaces or
/// commas. Lines starting with `#` are comments.
pub fn parse_round(text: &str) -> Result<Vec<[u8; 10]>, usize> {
    let mut round = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let numbers: Vec<u8> = line
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().map_err(|_| index + 1))
            .collect::<Result<_, _>>()?;
        round.push(numbers.try_into().map_err(|_| index + 1)?);
    }
    Ok(round)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_scores() {
        assert_eq!(score(&[5, 1, 5, 1, 5, 1, 5, 1, 5, 1]), Some(100.0));
        assert_eq!(score(&[1, 5, 1, 5, 1, 5, 1, 5, 1, 5]), Some(0.0));
        assert_eq!(score(&[3; 10]), Some(50.0));
        assert_eq!(score(&[4, 2, 4, 2, 4, 2, 4, 2, 4, 2]), Some(75.0));
        assert_eq!(score(&[0, 2, 4, 2, 4, 2, 4, 2, 4, 2]), None);
        assert_eq!(STATEMENTS.len(), 10);
    }

    #[test]
    fn round_summary() {
        let round = parse_round(
            "# p1..p3\n4 2 4 2 4 2 4 2 4 2\n5,1,5,1,5,1,5,1,5,1\n3 3 3 3 3 3 3 3 3 3\n",
        )
        .unwrap();
        let summary = summarise(&round).unwrap();
        assert_eq!(summary.participants, 3);
        assert_eq!(summary.mean, 75.0);
        assert_eq!(summary.lowest, 50.0);
        assert_eq!(summary.highest, 100.0);
        assert!(summary.above_benchmark);
        assert_eq!(parse_round("1 2 3"), Err(1));
        assert_eq!(parse_round("# ok\n1 2 x 4 5 1 2 3 4 5"), Err(2));
        assert!(summarise(&[]).is_none());
    }
}
