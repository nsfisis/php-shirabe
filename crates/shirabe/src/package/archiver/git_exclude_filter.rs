//! ref: composer/src/Composer/Package/Archiver/GitExcludeFilter.php sha1:e40754ac7554f0e17c2f59d77f0a4dba690e24a5

use crate::package::archiver::{BaseExcludeFilter, BaseExcludeFilterBase};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{
    RuntimeException, bformat, file, file_exists, path_from_bytes, php_regex, preg_is_match,
    preg_match, preg_split, preg_split_with_limit, stripcslashes, strrpos, trim,
};

pub struct GitExcludeFilter {
    inner: BaseExcludeFilterBase,
    excluded_dirs: std::cell::RefCell<IndexMap<BString, bool>>,
    /// macro name => [attribute name, whether it is set]
    macros: IndexMap<BString, Vec<(BString, bool)>>,
}

impl GitExcludeFilter {
    pub fn new(source_path: impl Into<std::path::PathBuf>) -> anyhow::Result<Self> {
        let source_path = source_path.into();
        let gitattributes_path = bformat!("{source_path}/.gitattributes");
        let mut filter = Self {
            inner: BaseExcludeFilterBase::new(source_path),
            excluded_dirs: std::cell::RefCell::new(IndexMap::new()),
            macros: IndexMap::new(),
        };

        if file_exists(path_from_bytes(&gitattributes_path)) {
            let Some(lines) = file(path_from_bytes(&gitattributes_path), 0) else {
                return Err(
                    RuntimeException::new(bformat!("Could not read {gitattributes_path}")).into(),
                );
            };

            // macros apply to every line, wherever they are defined
            for line in &lines {
                if let Some((pattern, attributes)) = Self::parse_line(trim(line).as_bstr())
                    && let Some(name) = Self::get_macro_name(pattern.as_bstr())
                {
                    filter.macros.insert(name, attributes);
                }
            }

            let patterns = filter
                .inner
                .parse_lines(lines, |line| filter.parse_git_attributes_line(line));
            filter.inner.exclude_patterns.extend(patterns);
        }

        Ok(filter)
    }

    fn is_excluded_dir(&self, dir: &BStr) -> bool {
        if let Some(&excluded) = self.excluded_dirs.borrow().get(dir) {
            return excluded;
        }

        let excluded = strrpos(dir, "/")
            .is_some_and(|pos| pos > 0 && self.is_excluded_dir(dir[..pos].as_bstr()))
            || self.inner.filter(dir, false);
        self.excluded_dirs
            .borrow_mut()
            .insert(dir.to_owned(), excluded);

        excluded
    }

    /// Callback parser which finds export-ignore rules in git attribute lines
    pub fn parse_git_attributes_line(
        &self,
        line: impl AsRef<[u8]>,
    ) -> Option<(BString, bool, bool)> {
        let (pattern, attributes) = Self::parse_line(line.as_ref().as_bstr())?;

        if pattern.starts_with(b"!")
            || (pattern.len() > "[attr]".len() && pattern.starts_with(b"[attr]"))
        {
            return None;
        }

        let export_ignore = self.resolve_export_ignore(&attributes, &IndexSet::new())?;

        Some(BaseExcludeFilterBase::generate_pattern(
            bformat!("{}{pattern}", if export_ignore { "" } else { "!" }).as_bstr(),
        ))
    }

    fn parse_line(line: &BStr) -> Option<(BString, Vec<(BString, bool)>)> {
        let (pattern, attribute_list) = if let Some(matches) = preg_match(
            php_regex!(r#"~^"((?:[^"\\]|\\(?:[abfnrtv"\\]|[0-3][0-7]{2}))*)"(.*)$~D"#),
            line,
        ) {
            (
                stripcslashes(matches.get(1).unwrap_or_default()),
                BString::from(matches.get(2).unwrap_or_default()),
            )
        } else {
            let mut parts = preg_split_with_limit(php_regex!(r"#\s+#"), line, 2).into_iter();
            (
                parts.next().unwrap_or_default(),
                parts.next().unwrap_or_default(),
            )
        };

        if pattern.is_empty() {
            return None;
        }

        let mut attributes = vec![];
        for attribute in preg_split(php_regex!(r"#\s+#"), &attribute_list) {
            if attribute.is_empty() {
                continue;
            }
            let matches = preg_match(
                php_regex!(r"{^([!-]?)([A-Za-z0-9_.][A-Za-z0-9_.-]*)(=.*)?$}D"),
                &attribute,
            )?;
            let name = BString::from(matches.get(2).unwrap_or_default());
            if !Self::is_attribute_name(name.as_bstr()) {
                return None;
            }

            let is_set = matches.get(1).unwrap_or_default().is_empty() && matches.get(3).is_none();
            attributes.push((name, is_set));
        }

        Some((pattern, attributes))
    }

    // Regex pattern compatibility:
    // PHP's ATTRIBUTE_NAME is `(?!builtin_)[A-Za-z0-9_.][A-Za-z0-9_.-]*`. The regex crate has no
    // look-ahead, so the patterns capture the name without it and the prefix is checked here.
    fn is_attribute_name(name: &BStr) -> bool {
        !name.starts_with(b"builtin_")
            && preg_is_match(php_regex!(r"{^[A-Za-z0-9_.][A-Za-z0-9_.-]*$}D"), name)
    }

    fn get_macro_name(pattern: &BStr) -> Option<BString> {
        let name = pattern.strip_prefix(b"[attr]")?.as_bstr();

        Self::is_attribute_name(name).then(|| name.to_owned())
    }

    /// Applies attributes in order, expanding set macros in place
    fn resolve_export_ignore(
        &self,
        attributes: &[(BString, bool)],
        expanding: &IndexSet<BString>,
    ) -> Option<bool> {
        let mut export_ignore = None;
        for (name, set) in attributes {
            if name == "export-ignore" {
                export_ignore = Some(*set);
            } else if *set
                && !expanding.contains(name)
                && let Some(attributes) = self.macros.get(name)
            {
                let mut expanding = expanding.clone();
                expanding.insert(name.clone());
                export_ignore = self
                    .resolve_export_ignore(attributes, &expanding)
                    .or(export_ignore);
            }
        }

        export_ignore
    }
}

impl BaseExcludeFilter for GitExcludeFilter {
    /// git archive skips export-ignored directories without looking inside,
    /// so a later rule cannot re-include anything below them
    fn filter(&self, relative_path: &BStr, exclude: bool) -> bool {
        if let Some(pos) = strrpos(relative_path, "/")
            && pos > 0
            && self.is_excluded_dir(relative_path[..pos].as_bstr())
        {
            return true;
        }

        self.inner.filter(relative_path, exclude)
    }
}
