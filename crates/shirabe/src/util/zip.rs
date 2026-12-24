//! ref: composer/src/Composer/Util/Zip.php sha1:41a4e8547c3f87cadac6b8308ee6f380b07163c6

use crate::util::Platform;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    RuntimeException, ZipArchive, bformat, dirname, extension_loaded, implode, stream_get_contents,
};

pub struct Zip;

impl Zip {
    pub fn get_composer_json(path_to_zip: &std::path::Path) -> anyhow::Result<Option<BString>> {
        if !extension_loaded("zip") {
            return Err(RuntimeException::new(BString::from(
                "The Zip Util requires PHP's zip extension",
            ))
            .into());
        }

        let mut zip = ZipArchive::new();
        if zip.open(path_to_zip, 0).is_err() {
            return Ok(None);
        }

        if zip.num_files == 0 {
            zip.close();
            return Ok(None);
        }

        let found_file_index = Self::locate_file(&zip, BStr::new("composer.json"))?;

        let mut content: Option<BString> = None;
        let configuration_file_name = zip
            .get_name_index(found_file_index)
            .expect("locate_file returns an existing index");
        let stream = zip.get_stream(&configuration_file_name);

        if let Some(stream) = &stream {
            content = stream_get_contents(stream).map(BString::from);
        }

        zip.close();

        Ok(content)
    }

    fn locate_file(zip: &ZipArchive, filename: &BStr) -> anyhow::Result<i64> {
        // return root composer.json if it is there and is a file
        if let Some(index) = zip.locate_name(filename)
            && zip.get_from_index(index).is_some()
        {
            return Ok(index);
        }

        let mut top_level_paths: IndexMap<BString, bool> = IndexMap::new();
        for i in 0..zip.num_files {
            let Some(name) = zip.get_name_index(i) else {
                continue;
            };
            let dir_name = dirname(&name);

            // ignore well-known OS/editor metadata entries (resource forks, thumbnail caches, etc.)
            if Platform::is_metadata_path(&name) {
                continue;
            }

            // handle archives with proper TOC
            if dir_name == "." {
                top_level_paths.insert(name, true);
                if top_level_paths.len() > 1 {
                    return Err(RuntimeException::new(bformat!("Archive has more than one top level directories, and no composer.json was found on the top level, so it's an invalid archive. Top level paths found were: {}", implode(",", &top_level_paths.keys().cloned().collect::<Vec<_>>())))
                    .into());
                }
                continue;
            }

            // handle archives which do not have a TOC record for the directory itself
            if !dir_name.contains_str("\\") && !dir_name.contains_str("/") {
                top_level_paths.insert(bformat!("{dir_name}/"), true);
                if top_level_paths.len() > 1 {
                    return Err(RuntimeException::new(bformat!("Archive has more than one top level directories, and no composer.json was found on the top level, so it's an invalid archive. Top level paths found were: {}", implode(",", &top_level_paths.keys().cloned().collect::<Vec<_>>())))
                    .into());
                }
            }
        }

        if !top_level_paths.is_empty() {
            let first_key = top_level_paths.keys().next().unwrap().clone();
            if let Some(index) = zip.locate_name(bformat!("{first_key}{filename}"))
                && zip.get_from_index(index).is_some()
            {
                return Ok(index);
            }
        }

        Err(RuntimeException::new(BString::from(
            "No composer.json found either at the top level or within the topmost directory",
        ))
        .into())
    }
}
