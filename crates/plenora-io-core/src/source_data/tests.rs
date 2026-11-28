use super::*;
#[test]
fn cursori_indipendenti_con_una_sola_apertura() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source");
    std::fs::write(&path, b"abcdef").unwrap();
    let aperture = std::cell::Cell::new(0);
    let source = SourceData::from(path)
        .pin_with(|path| {
            aperture.set(aperture.get() + 1);
            std::fs::File::open(path)
        })
        .unwrap();
    let clone = source.clone().pin_with(|_| panic!("riapertura")).unwrap();
    let mut first = source.open().unwrap();
    let mut second = clone.open().unwrap();
    first.seek(SeekFrom::Start(3)).unwrap();
    let mut bytes = [0; 2];
    second.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"ab");
    first.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"de");
    second.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"cd");
    assert_eq!(aperture.get(), 1);
}
