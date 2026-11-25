//! The loc chain the skills and tech trees look strings up in (S3b-1): the enabled mods' loc maps from the highest
//! priority mod down, then the vanilla loc cache. The first non-empty hit wins (the TypeScript `getLoc` skips an
//! empty string). Mods win over vanilla; this is an intentional change for skills (the TypeScript put vanilla first).
use std::cell::RefCell;
use std::collections::HashMap;

pub type VanillaLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

pub struct LocChain<'a> {
    /// Highest priority first.
    mods: Vec<&'a HashMap<String, String>>,
    vanilla: VanillaLookup<'a>,
    memo: RefCell<HashMap<String, Option<String>>>,
}

impl<'a> LocChain<'a> {
    pub fn new(
        mods_highest_priority_first: Vec<&'a HashMap<String, String>>,
        vanilla: VanillaLookup<'a>,
    ) -> Self {
        LocChain {
            mods: mods_highest_priority_first,
            vanilla,
            memo: RefCell::new(HashMap::new()),
        }
    }

    /// First non-empty hit, memoised.
    pub fn get(&self, key: &str) -> Option<String> {
        if let Some(hit) = self.memo.borrow().get(key) {
            return hit.clone();
        }
        let found = self
            .mods
            .iter()
            .find_map(|m| m.get(key).filter(|v| !v.is_empty()).cloned())
            .or_else(|| (self.vanilla)(key).filter(|v| !v.is_empty()));
        self.memo
            .borrow_mut()
            .insert(key.to_string(), found.clone());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_win_in_priority_order_and_empty_values_are_skipped() {
        let hi: HashMap<String, String> = [("a", "hi"), ("b", "")]
            .map(|(k, v)| (k.into(), v.into()))
            .into();
        let lo: HashMap<String, String> = [("a", "lo"), ("b", "lo-b"), ("c", "lo-c")]
            .map(|(k, v)| (k.into(), v.into()))
            .into();
        let vanilla = |k: &str| match k {
            "a" | "d" => Some(format!("van-{k}")),
            "c" => Some(String::new()),
            _ => None,
        };
        let chain = LocChain::new(vec![&hi, &lo], &vanilla);
        assert_eq!(chain.get("a").as_deref(), Some("hi"));
        assert_eq!(chain.get("b").as_deref(), Some("lo-b"));
        assert_eq!(chain.get("c").as_deref(), Some("lo-c"));
        assert_eq!(chain.get("d").as_deref(), Some("van-d"));
        assert_eq!(chain.get("e"), None);
    }
}
