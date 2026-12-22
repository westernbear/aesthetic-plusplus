use aesthetic_plusplus_ir::RevealUnit;

#[test]
fn reveal_units_follow_authored_lines_words_and_hangul_syllables() {
    let text = "손에 쥐는\n순간";
    assert_eq!(RevealUnit::Line.units(text), ["손에 쥐는", "순간"]);
    assert_eq!(RevealUnit::Word.units(text), ["손에", "쥐는", "순간"]);
    assert_eq!(RevealUnit::Char.units(text), ["손", "에", "쥐", "는", "순", "간"]);
    assert_eq!(RevealUnit::Line.units("a\r\n\nb\n"), ["a", "b"]);
}
