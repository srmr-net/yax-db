//! Reviewed corrections for normalized assert-string-value expectations.
//! The original catalog assertion always runs first.
use super::*;

struct Defect {
    suite: &'static str,
    revision: &'static str,
    id: &'static str,
    published: &'static str,
    corrected: &'static str,
    explanation: &'static str,
    upstream: &'static str,
}

const REGISTRY: &[Defect] = &[Defect {
    suite: "qt3",
    revision: "201a6e466940cdfc727f4babfedcde5332b9f578",
    id: "fn-format-date/format-date-011",
    published: "[2006-01-30:5]",
    corrected: "[2006-01-30:1]",
    explanation: "The week's Thursday is 2006-02-02, so January 30 belongs to week 1 of February.",
    upstream: "https://github.com/qt4cg/qt4tests/commit/01e063e34b7587878cd50fc8f72e8f44ae92a0e2",
}];

pub struct Review {
    entry: &'static Defect,
    state: &'static str,
    expected: Option<String>,
}

pub fn lookup(suite: &str, revision: &str, id: &str, case: &Element) -> Option<Review> {
    let entry = REGISTRY.iter().find(|d| d.suite == suite && d.id == id)?;
    let assertion = case
        .child("result")
        .and_then(|r| match r.children.as_slice() {
            [a] if a.name == "assert-string-value"
                && matches!(a.get("normalize-space"), "true" | "1")
                && a.children.is_empty() =>
            {
                Some(assertions::normalize(&a.text))
            }
            _ => None,
        });
    let mut review = Review {
        entry,
        state: "REVIEW_REQUIRED",
        expected: None,
    };
    if let Some(text) = assertion {
        let occurrences = |token: &str| text.split(' ').filter(|s| *s == token).count();
        match (occurrences(entry.published), occurrences(entry.corrected)) {
            (0, 1) => review.state = "UPSTREAM_CORRECTED",
            (1, 0) if revision == entry.revision => {
                review.state = "CORRECTION_NOT_MET";
                review.expected = Some(
                    text.split(' ')
                        .map(|s| {
                            if s == entry.published {
                                entry.corrected
                            } else {
                                s
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            _ => {}
        }
    }
    Some(review)
}

impl Review {
    pub fn expected(&self) -> Option<&str> {
        self.expected.as_deref()
    }
    pub fn report(&self, known: bool) -> Value {
        let d = self.entry;
        json!({"state":if known{"KNOWN_DEFECT"}else{self.state},
            "suite":d.suite,"revision":d.revision,"id":d.id,
            "published":d.published,"corrected":d.corrected,
            "explanation":d.explanation,"upstream":d.upstream})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn review(rev: &str, text: &str) -> Review {
        let case=catalog::parse(&format!(r#"<test-case><result><assert-string-value normalize-space="true">{text}</assert-string-value></result></test-case>"#)).unwrap();
        lookup("qt3", rev, REGISTRY[0].id, &case).unwrap()
    }
    #[test]
    fn correction_is_revision_bound_and_preserves_surrounding_values() {
        let d = &REGISTRY[0];
        let active = review(d.revision, "before \n [2006-01-30:5] after");
        assert_eq!(active.expected(), Some("before [2006-01-30:1] after"));
        for stale in [
            review("later", d.published),
            review(d.revision, "other"),
            review(d.revision, "[2006-01-30:5] [2006-01-30:5]"),
        ] {
            assert_eq!(stale.expected(), None);
            assert_eq!(stale.report(false)["state"], "REVIEW_REQUIRED");
        }
        let fixed = review("later", d.corrected);
        assert_eq!(fixed.expected(), None);
        assert_eq!(fixed.report(false)["state"], "UPSTREAM_CORRECTED");
        assert!(lookup("qt4", d.revision, d.id, &Element::default()).is_none());
    }
}
