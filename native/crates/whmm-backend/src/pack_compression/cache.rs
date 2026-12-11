use std::collections::HashMap;
use std::sync::Mutex;

use super::policy::PackAnalysis;

#[derive(Default)]
pub(crate) struct AnalysisCache {
    entries: Mutex<HashMap<String, (String, String, PackAnalysis)>>,
}
impl AnalysisCache {
    pub(crate) fn get(&self, path: &str, generation: &str, source: &str) -> Option<PackAnalysis> {
        self.entries
            .lock()
            .ok()?
            .get(path)
            .filter(|(g, s, _)| g == generation && s == source)
            .map(|(_, _, p)| p.clone())
    }
    pub(crate) fn put(&self, path: String, generation: String, source: String, pack: PackAnalysis) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|key, _| key != &path);
            entries.insert(path, (generation, source, pack));
        }
    }
    pub(crate) fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }
}
