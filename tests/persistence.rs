use std::{fs, io};
use yax_db::Document;

#[test]
fn reopen_query_and_replace() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("yax-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("books.yax");
    assert_eq!(
        Document::open(&path).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    Document::from_xml("<books><book id='7'>Rust</book></books>")?.save(&path)?;
    let doc = Document::open(&path)?;
    assert_eq!(doc.query("/books/book/text()")?, ["Rust"]);
    assert_eq!(doc.query("//@id")?, ["7"]);
    Document::from_xml("<a:r xmlns:a='urn:r'>a long external value</a:r>")?.save(&path)?;
    let reopened = Document::open(&path)?;
    assert_eq!(
        reopened
            .xpath()?
            .query_with_namespaces("/a:r", &[("a", "urn:r")])?,
        ["a long external value"]
    );
    assert_eq!(doc.value(4), Some("Rust"));
    let subdir = dir.join("existing");
    fs::create_dir(&subdir)?;
    assert!(doc.save(&subdir).is_err());
    assert_eq!(fs::read_dir(&dir)?.count(), 2);
    fs::remove_dir(&subdir)?;
    fs::remove_file(path)?;
    fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn mapped_records_and_blobs_survive_replacement() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("yax-map-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("source.yax");
    let copy = dir.join("copy.yax");
    let text = "a long external value café";
    Document::from_xml(&format!("<p:r xmlns:p='u' a='7'><e>{text}</e><f/></p:r>"))?.save(&path)?;
    let original = fs::read(&path)?;
    // SAFETY: this test owns the directory and only replaces the file by rename.
    let doc = unsafe { Document::open_mapped(&path)? };
    let t = doc.table();
    assert_eq!(t.first_child(1), Some(3));
    assert_eq!(t.parent(4), Some(3));
    assert_eq!(t.next_sibling(3), Some(5));
    assert!(t.descendants(1).unwrap().eq([3, 4, 5]));
    assert_eq!(doc.name(1).unwrap().prefix, "p");
    assert_eq!(doc.value(2), Some("7"));
    assert_eq!(doc.value(4), Some(text));
    // Both inline and external strings borrow the original contiguous mapping.
    let base = t.records().as_ptr() as usize - 28;
    assert_eq!(
        doc.value(2).unwrap().as_ptr() as usize,
        base + 28 + 2 * 32 + 17
    );
    assert_eq!(
        doc.value(4).unwrap().as_ptr() as usize,
        base + original.len() - text.len()
    );
    doc.save(&copy)?;
    assert_eq!(fs::read(&copy)?, original);
    Document::from_xml("<new/>")?.save(&path)?;
    assert_eq!(doc.query("//e/text()")?, [text]);
    assert_eq!(Document::open(&path)?.name(1).unwrap().local, "new");
    drop(doc);
    for len in [0, 27, original.len() - 1] {
        fs::write(&path, &original[..len])?;
        // SAFETY: file is unchanged for this call and the result drops here.
        assert!(unsafe { Document::open_mapped(&path) }.is_err());
    }
    let mut corrupt = original;
    corrupt[28 + 4 * 32 + 17] = 1;
    fs::write(&path, corrupt)?;
    // SAFETY: as above.
    assert!(unsafe { Document::open_mapped(&path) }.is_err());
    fs::remove_file(path)?;
    fs::remove_file(copy)?;
    fs::remove_dir(dir)?;
    Ok(())
}
