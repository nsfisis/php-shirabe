//! ref: composer/src/Composer/Util/Tar.php sha1:82509019883bdd91a4cafb4b6fc5201220ca96e8

use crate::util::Platform;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::{PharData, RuntimeException, bformat, implode};

pub struct Tar;

impl Tar {
    pub fn get_composer_json(path_to_archive: &std::path::Path) -> anyhow::Result<Option<BString>> {
        // Guard against unsafe Phar/PharData metadata handling on PHP < 8.0
        Platform::assert_phar_metadata_safe()?;

        let phar = PharData::new(path_to_archive)?;

        if !phar.valid() {
            return Ok(None);
        }

        Ok(Some(Self::extract_composer_json_from_folder(&phar)?))
    }

    fn extract_composer_json_from_folder(phar: &PharData) -> anyhow::Result<BString> {
        if let Some(file) = phar.get("composer.json") {
            return Ok(file.get_content()?.into());
        }

        let mut top_level_paths: IndexMap<BString, bool> = IndexMap::new();
        for folder_file in phar.iter() {
            let name = folder_file.get_basename();

            if Platform::is_metadata_path(&name) {
                continue;
            }

            if folder_file.is_dir() {
                top_level_paths.insert(name, true);
                if top_level_paths.len() > 1 {
                    return Err(RuntimeException::new(bformat!("Archive has more than one top level directories, and no composer.json was found on the top level, so it's an invalid archive. Top level paths found were: {}", implode(",", &top_level_paths.keys().collect::<Vec<_>>()))).into());
                }
            }
        }

        let composer_json_path = bformat!(
            "{}/composer.json",
            top_level_paths.keys().next().cloned().unwrap_or_default()
        );
        if !top_level_paths.is_empty()
            && let Some(file) = phar.get(&composer_json_path)
        {
            return Ok(file.get_content()?.into());
        }

        Err(RuntimeException::new(BString::from(
            "No composer.json found either at the top level or within the topmost directory",
        ))
        .into())
    }
}
