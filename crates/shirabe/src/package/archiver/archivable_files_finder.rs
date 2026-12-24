//! ref: composer/src/Composer/Package/Archiver/ArchivableFilesFinder.php sha1:3be240fb1f84af4be28bbe15608b4eab97d7f861

use crate::package::archiver::{BaseExcludeFilter, ComposerExcludeFilter, GitExcludeFilter};
use crate::util::Filesystem;
use bstr::{BStr, BString};
use shirabe_php_shim::{
    RuntimeException, bformat, path_to_bytes, php_regex, preg_is_match, preg_quote, preg_replace,
    realpath,
};
use shirabe_symfony_finder::Finder;

pub struct ArchivableFilesFinder {
    finder: Finder,
    inner_iter: Box<dyn Iterator<Item = std::path::PathBuf>>,
}

impl std::fmt::Debug for ArchivableFilesFinder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchivableFilesFinder")
            .field("finder", &self.finder)
            .finish()
    }
}

impl ArchivableFilesFinder {
    pub fn new(
        sources: impl AsRef<std::path::Path>,
        excludes: Vec<BString>,
        ignore_filters: bool,
    ) -> anyhow::Result<Self> {
        let sources = sources.as_ref();
        let fs = Filesystem::new(None);

        let sources_real_path = realpath(sources);
        if sources_real_path.is_none() {
            return Err(RuntimeException::new(bformat!(
                "Could not realpath() the source directory \"{sources}\""
            ))
            .into());
        }
        let sources = fs.normalize_path(sources_real_path.unwrap());

        let filters: Vec<Box<dyn BaseExcludeFilter>> = if ignore_filters {
            vec![]
        } else {
            vec![
                Box::new(GitExcludeFilter::new(sources.clone())?),
                Box::new(ComposerExcludeFilter::new(sources.clone(), excludes)),
            ]
        };

        let mut finder = Finder::new();

        let sources_clone = sources.clone();
        let filter = move |file: &std::path::Path| -> bool {
            let Some(realpath) = realpath(file) else {
                return false;
            };
            let realpath = fs.normalize_path(&realpath);
            // with the separator, so that a link into /path/to/sources-other is not taken for one into /path/to/sources
            if file.is_symlink()
                && !bformat!("{realpath}/").starts_with(&bformat!("{sources_clone}/"))
            {
                return false;
            }

            let relative_path = preg_replace(
                bformat!(
                    "#^{}#",
                    preg_quote(path_to_bytes(&sources_clone), Some(b'#'))
                ),
                "",
                path_to_bytes(&realpath),
            );

            // the finder never enters VCS directories, a link must not bring their files (.git/config) in either
            if file.is_symlink()
                && preg_is_match(
                    php_regex!(
                        r"#/(?:\.svn|_svn|CVS|_darcs|\.arch-params|\.monotone|\.bzr|\.git|\.hg)(?:/|$)#"
                    ),
                    &relative_path,
                )
            {
                return false;
            }

            let mut exclude = false;
            for f in &filters {
                exclude = f.filter(BStr::new(&relative_path), exclude);
            }

            !exclude
        };

        finder
            .r#in(&sources)
            .filter(Box::new(filter))
            .ignore_vcs(true)
            .ignore_dot_files(false)
            .sort_by_name();

        let inner_iter: Box<dyn Iterator<Item = std::path::PathBuf>> =
            Box::new(finder.get_iterator());

        Ok(Self { finder, inner_iter })
    }

    pub fn accept(&self, current: &std::path::Path) -> bool {
        if !current.is_dir() {
            return true;
        }

        match std::fs::read_dir(current) {
            Ok(mut iter) => iter.next().is_none(),
            Err(_) => false,
        }
    }
}

impl Iterator for ArchivableFilesFinder {
    type Item = std::path::PathBuf;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let item = self.inner_iter.next()?;
            if self.accept(&item) {
                return Some(item);
            }
        }
    }
}
