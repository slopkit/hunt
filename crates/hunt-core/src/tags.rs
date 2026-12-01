//! Cucumber tag expressions (`@smoke and not @prod-safe`).

use anyhow::{Result, anyhow};
use gherkin::tagexpr::TagOperation;

#[derive(Debug, Clone)]
pub struct TagFilter(TagOperation);

impl TagFilter {
    pub fn parse(expr: &str) -> Result<Self> {
        expr.parse::<TagOperation>()
            .map(TagFilter)
            .map_err(|e| anyhow!("invalid tag expression {expr:?}: {e}"))
    }

    /// `tags` are given without the leading `@`.
    pub fn matches(&self, tags: &[String]) -> bool {
        eval(&self.0, tags)
    }
}

fn eval(op: &TagOperation, tags: &[String]) -> bool {
    match op {
        TagOperation::And(a, b) => eval(a, tags) && eval(b, tags),
        TagOperation::Or(a, b) => eval(a, tags) || eval(b, tags),
        TagOperation::Not(a) => !eval(a, tags),
        TagOperation::Tag(t) => {
            let t = t.trim_start_matches('@');
            tags.iter().any(|have| have == t)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn evaluates_expressions() {
        let f = TagFilter::parse("@smoke and not @slow").unwrap();
        assert!(f.matches(&tags(&["smoke"])));
        assert!(!f.matches(&tags(&["smoke", "slow"])));
        assert!(!f.matches(&tags(&["billing"])));

        let f = TagFilter::parse("@a or (@b and @c)").unwrap();
        assert!(f.matches(&tags(&["a"])));
        assert!(f.matches(&tags(&["b", "c"])));
        assert!(!f.matches(&tags(&["b"])));
    }
}
