//! ref: composer/vendor/composer/class-map-generator/src/ClassMap.php sha1:f5e70471834496b3333ee54127064b3bd97b9705

use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    OutOfBoundsException, bformat, php_regex, php_str, preg_is_match, preg_match, rtrim_chars,
    strpos, strtr,
};

#[derive(Debug, Clone)]
pub struct PsrViolationEntry {
    pub warning: BString,
    pub class_name: BString,
}

#[derive(Debug)]
pub struct ClassMap {
    pub map: IndexMap<BString, BString>,
    ambiguous_classes: IndexMap<BString, Vec<BString>>,
    psr_violations: IndexMap<BString, Vec<PsrViolationEntry>>,
    /// Results of get_ambiguous_folders by filter
    ambiguous_folders_cache: IndexMap<Option<BString>, Vec<Vec<BString>>>,
}

impl Default for ClassMap {
    fn default() -> Self {
        Self::new()
    }
}

impl ClassMap {
    pub const DEFAULT_DUPLICATES_FILTER: &'static BStr =
        php_str(b"{(?:^|/)(test|fixture|example|stub)s?/}i");

    pub fn new() -> Self {
        ClassMap {
            map: IndexMap::new(),
            ambiguous_classes: IndexMap::new(),
            psr_violations: IndexMap::new(),
            ambiguous_folders_cache: IndexMap::new(),
        }
    }

    /// Returns the class map, which is a list of paths indexed by class name
    pub fn get_map(&self) -> &IndexMap<BString, BString> {
        &self.map
    }

    /// Returns warning strings containing details about PSR-0/4 violations that were detected
    pub fn get_psr_violations(&self) -> Vec<BString> {
        if self.psr_violations.is_empty() {
            return vec![];
        }

        self.psr_violations
            .values()
            .flatten()
            .map(|violation| violation.warning.clone())
            .collect()
    }

    /// A map of class names to their list of ambiguous paths
    ///
    /// Pass `None` for `duplicates_filter` to disable filtering (equivalent to PHP's `false`).
    /// Pass `Some(pattern)` for a regex pattern to filter out matching paths.
    pub fn get_ambiguous_classes(
        &self,
        duplicates_filter: Option<&BStr>,
    ) -> anyhow::Result<IndexMap<BString, Vec<BString>>> {
        let duplicates_filter = match duplicates_filter {
            None => return Ok(self.ambiguous_classes.clone()),
            Some(pattern) => pattern,
        };

        let mut ambiguous_classes: IndexMap<BString, Vec<BString>> = IndexMap::new();
        for (class, paths) in &self.ambiguous_classes {
            let paths: Vec<BString> = paths
                .iter()
                .filter(|path| !preg_is_match(duplicates_filter, strtr(path, "\\", "/")))
                .cloned()
                .collect();
            if !paths.is_empty() {
                ambiguous_classes.insert(class.clone(), paths);
            }
        }

        Ok(ambiguous_classes)
    }

    /// A list of sets of paths which are identical except for their casing
    ///
    /// Case-insensitive filesystems (Windows, macOS) fold each such set into a single file or
    /// directory, so a project which autoloads correctly on a case-sensitive filesystem can behave
    /// differently there. This typically happens when a folder is renamed to a different casing: on
    /// a case-sensitive checkout src/Foo and src/foo then co-exist, while elsewhere they merge and
    /// the classes below them no longer match the casing of the folder they end up in.
    ///
    /// Every folder or file whose own name differs in casing is reported, while differences it only
    /// inherits from a parent folder are reported once at that parent's level.
    ///
    /// Pass `None` for `duplicates_filter` to disable filtering (equivalent to PHP's `false`).
    /// Pass `Some(pattern)` for a regex pattern to filter out matching paths. A set of paths is
    /// only left out when every path below it is ignored though, as a test folder merging with a
    /// production folder is still a problem for the latter.
    ///
    /// The result is cached until a class is added.
    pub fn get_ambiguous_folders(&mut self, duplicates_filter: Option<&BStr>) -> Vec<Vec<BString>> {
        let cache_key = duplicates_filter.map(BString::from);
        if let Some(cached) = self.ambiguous_folders_cache.get(&cache_key) {
            return cached.clone();
        }

        let folders = self.find_ambiguous_folders(duplicates_filter);
        self.ambiguous_folders_cache
            .insert(cache_key, folders.clone());

        folders
    }

    fn find_ambiguous_folders(&self, duplicates_filter: Option<&BStr>) -> Vec<Vec<BString>> {
        // a class found in several files only has one of them in the map, but the others are just
        // as relevant here, and typically are the renamed folder's stale copies
        let mut paths: Vec<BString> = self
            .map
            .values()
            .chain(self.ambiguous_classes.values().flatten())
            .map(|path| strtr(path, "\\", "/"))
            .collect();
        // sorted so the result does not depend on scan order, and so that each path can skip the
        // folders it shares with the previous one as those were already registered
        paths.sort();

        // folded prefix => first path seen for it, which has the lowest casing as paths are sorted
        let mut first: IndexMap<BString, BString> = IndexMap::new();
        // folded prefix => name of its last segment as written => first path seen with that name
        let mut variants: IndexMap<BString, IndexMap<BString, BString>> = IndexMap::new();
        let mut previous: &[u8] = b"";
        for path in &paths {
            // length of the common prefix with the previous path
            let common = path
                .iter()
                .zip(previous)
                .take_while(|(a, b)| a == b)
                .count();
            // cut back to the last / within it, as only whole folders were registered already
            let skip_until = path[..common].rfind_byte(b'/').unwrap_or(0);
            previous = path;

            // walk every prefix of the path, the full path included so that files which only
            // differ in casing are caught as well as the folders above them
            let folded_path = path.to_ascii_lowercase();
            // drive letters and stream wrapper schemes are never case sensitive so they are
            // skipped, see also ClassMapGenerator::normalize_path which matches the same prefixes
            let root_length = preg_match(
                php_regex!("{^(?:[0-9a-z]{2,}+:(?://(?:[a-z]:)?)?|[a-z]:)}i"),
                path,
            )
            .map_or(0, |r#match| r#match.get(0).unwrap_or_default().len());
            let mut offset = 0;
            for name in path.split_str("/") {
                let end = offset + name.len();
                if !name.is_empty() && end > root_length && end > skip_until {
                    let folded_prefix = folded_path[..end].as_bstr();
                    match first.get(folded_prefix) {
                        None => {
                            first.insert(folded_prefix.to_owned(), path[..end].into());
                        }
                        Some(first_path) => {
                            // a name written the same way as the first one only differs by its
                            // parents, which get reported at their own level
                            if &first_path[offset..] != name {
                                variants
                                    .entry(folded_prefix.to_owned())
                                    .or_default()
                                    .entry(name.into())
                                    .or_insert_with(|| path[..end].into());
                            }
                        }
                    }
                }
                offset = end + 1;
            }
        }

        if variants.is_empty() {
            return vec![];
        }

        // only look for paths which are not filtered out once something was found
        let relevant = duplicates_filter.map(|duplicates_filter| {
            let mut relevant: indexmap::IndexSet<BString> = indexmap::IndexSet::new();
            for path in &paths {
                if preg_is_match(duplicates_filter, path) {
                    continue;
                }
                let folded_path = path.to_ascii_lowercase();
                for separator in folded_path.find_iter("/") {
                    relevant.insert(folded_path[..separator].into());
                }
                relevant.insert(folded_path.into());
            }
            relevant
        });

        let mut ambiguous_paths: Vec<(BString, Vec<BString>)> = variants
            .into_iter()
            .filter(|(folded_prefix, _)| {
                relevant
                    .as_ref()
                    .is_none_or(|relevant| relevant.contains(folded_prefix))
            })
            .map(|(folded_prefix, names)| {
                // already sorted as the paths were walked in order
                let paths = std::iter::once(first[&folded_prefix].clone())
                    .chain(names.into_values())
                    .collect();
                (folded_prefix, paths)
            })
            .collect();
        ambiguous_paths.sort_by(|(a, _), (b, _)| a.cmp(b));

        ambiguous_paths
            .into_iter()
            .map(|(_, paths)| paths)
            .collect()
    }

    /// Sorts the class map alphabetically by class names
    pub fn sort(&mut self) {
        self.map.sort_keys();
    }

    pub fn add_class(&mut self, class_name: impl Into<BString>, path: impl Into<BString>) {
        let path = path.into();
        self.psr_violations
            .shift_remove(strtr(&path, "\\", "/").as_bstr());

        self.map.insert(class_name.into(), path);
        self.ambiguous_folders_cache.clear();
    }

    pub fn get_class_path(&self, class_name: impl AsRef<[u8]>) -> anyhow::Result<&BStr> {
        let class_name = class_name.as_ref().as_bstr();
        match self.map.get(class_name) {
            Some(path) => Ok(path.as_bstr()),
            None => Err(OutOfBoundsException::new(bformat!(
                "Class {class_name} is not present in the map"
            ))
            .into()),
        }
    }

    pub fn has_class(&self, class_name: impl AsRef<[u8]>) -> bool {
        self.map.contains_key(class_name.as_ref().as_bstr())
    }

    pub fn add_psr_violation(
        &mut self,
        warning: BString,
        class_name: impl Into<BString>,
        path: impl AsRef<[u8]>,
    ) {
        let path = rtrim_chars(strtr(path, "\\", "/"), "/");

        self.psr_violations
            .entry(path)
            .or_default()
            .push(PsrViolationEntry {
                warning,
                class_name: class_name.into(),
            });
    }

    pub fn clear_psr_violations_by_path(&mut self, path_prefix: impl AsRef<[u8]>) {
        let path_prefix = rtrim_chars(strtr(path_prefix, "\\", "/"), "/");

        self.psr_violations.retain(|path, _| {
            path != &path_prefix && strpos(path, bformat!("{path_prefix}/")) != Some(0)
        });
    }

    pub fn add_ambiguous_class(
        &mut self,
        class_name: impl Into<BString>,
        path: impl Into<BString>,
    ) {
        self.ambiguous_classes
            .entry(class_name.into())
            .or_default()
            .push(path.into());
        self.ambiguous_folders_cache.clear();
    }

    /// Get the raw psr violations
    pub fn get_raw_psr_violations(&self) -> &IndexMap<BString, Vec<PsrViolationEntry>> {
        &self.psr_violations
    }
}
