pub(crate) fn valid(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with("__")
        && name
            .chars()
            .all(|character| character.is_alphanumeric() || matches!(character, '-' | '_' | '.'))
}

fn cased(character: char) -> bool {
    character.is_lowercase() || character.is_uppercase()
}

fn case_ignorable(character: char) -> bool {
    !character.is_alphanumeric() && !character.is_whitespace()
}

pub(crate) fn fold(name: &str) -> String {
    let characters = name.chars().collect::<Vec<_>>();
    let mut folded = String::with_capacity(name.len());
    for (index, character) in characters.iter().copied().enumerate() {
        if character != 'Σ' {
            folded.extend(character.to_lowercase());
            continue;
        }
        let before = characters[..index]
            .iter()
            .rev()
            .copied()
            .find(|held| !case_ignorable(*held));
        let after = characters[index + 1..]
            .iter()
            .copied()
            .find(|held| !case_ignorable(*held));
        let final_sigma = before.is_some_and(cased) && !after.is_some_and(cased);
        folded.push(if final_sigma { 'ς' } else { 'σ' });
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_spatialdata_rules() {
        assert!(valid("cell-1_x.y"));
        assert!(valid("细胞1"));
        assert!(!valid(""));
        assert!(!valid("."));
        assert!(!valid(".."));
        assert!(!valid("__hidden"));
        assert!(!valid("with space"));
        assert!(!valid("a/b"));
        assert_eq!(fold("Cells"), fold("cells"));
        assert_eq!(fold("Σ"), fold("σ"));
        assert_eq!(fold("ΟΣ"), fold("ος"));
        assert_eq!(fold("ΟΣΑ"), fold("οσα"));
        assert_eq!(fold("Cells"), "cells");
    }
}
