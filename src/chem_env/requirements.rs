//! Element, bond and topology prefilters derived from SMIRKS.

use super::*;

/// Compute a bitmask of atomic numbers that MUST appear in the target molecule
/// for `smirks` to have any chance of matching. Reads the reactant side of the
/// SMIRKS and extracts explicit element symbols from bracket atoms and bare atoms.
/// Returns 0 if the SMIRKS is empty (graph-based rule) or cannot be parsed.
pub(super) fn required_elements_from_smirks(smirks: &str) -> u64 {
    let reactant = match smirks.split(">>").next() {
        Some(r) if !r.is_empty() => r,
        _ => return 0,
    };
    // Map element symbol → atomic number for elements common in organic chemistry.
    // Only symbols that unambiguously appear as bare uppercase tokens in SMIRKS.
    const ELEMENTS: &[(&str, u64)] = &[
        ("Cl", 17),
        ("Br", 35),
        ("Si", 14),
        ("Se", 34),
        ("Te", 52),
        ("Sn", 50),
        ("Zn", 30),
        ("Pd", 46),
        ("Cu", 29),
        ("Fe", 26),
        ("B", 5),
        ("C", 6),
        ("N", 7),
        ("O", 8),
        ("F", 9),
        ("P", 15),
        ("S", 16),
        ("I", 53),
    ];
    let mut mask: u64 = 0;
    // Scan bracket atoms like [N:1], [c:2], [Cl], [NH2:3]
    let bytes = reactant.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            i += 1;
            // Skip stereo / charge prefix chars
            while i < bytes.len() && matches!(bytes[i], b'@' | b'+' | b'-' | b'#') {
                i += 1;
            }
            // Read element (1-2 uppercase letters, possibly followed by lowercase)
            for (sym, an) in ELEMENTS {
                let end = i + sym.len();
                if end <= bytes.len() && bytes[i..end].eq_ignore_ascii_case(sym.as_bytes()) {
                    mask |= 1u64 << an;
                    break;
                }
            }
        }
        i += 1;
    }
    mask
}

/// Conservative per-element atom-count lower bounds for a SMIRKS target side.
///
/// Only unambiguous bracket atoms are counted. Atom alternatives (`,`),
/// negation, recursive SMARTS, wildcards, unknown elements, and hydrogen are
/// skipped deliberately. Skipping weakens the prefilter but preserves the
/// essential no-false-negative contract.
pub(super) fn required_element_counts_from_smirks(smirks: &str) -> Vec<(u8, u16)> {
    fn atomic_number(symbol: &[u8]) -> Option<u8> {
        match symbol {
            b"B" | b"b" => Some(5),
            b"C" | b"c" => Some(6),
            b"N" | b"n" => Some(7),
            b"O" | b"o" => Some(8),
            b"F" => Some(9),
            b"Si" => Some(14),
            b"P" | b"p" => Some(15),
            b"S" | b"s" => Some(16),
            b"Cl" => Some(17),
            b"Fe" => Some(26),
            b"Cu" => Some(29),
            b"Zn" => Some(30),
            b"Se" | b"se" => Some(34),
            b"Br" => Some(35),
            b"Pd" => Some(46),
            b"Sn" => Some(50),
            b"Te" | b"te" => Some(52),
            b"I" => Some(53),
            _ => None,
        }
    }

    let lhs = match smirks.split_once(">>") {
        Some((lhs, _)) if !lhs.is_empty() => lhs.as_bytes(),
        _ => return Vec::new(),
    };
    let mut counts = [0u16; 64];
    let mut i = 0;
    while i < lhs.len() {
        if lhs[i] != b'[' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let Some(relative_end) = lhs[start..].iter().position(|&byte| byte == b']') else {
            break;
        };
        let end = start + relative_end;
        let atom = &lhs[start..end];
        i = end + 1;

        if atom.is_empty()
            || atom.contains(&b',')
            || atom.contains(&b'$')
            || atom.first().is_some_and(|byte| matches!(byte, b'!' | b'*'))
        {
            continue;
        }

        let mut cursor = 0;
        while cursor < atom.len() && atom[cursor].is_ascii_digit() {
            cursor += 1;
        }
        let atomic_number = if atom.get(cursor) == Some(&b'#') {
            cursor += 1;
            let number_start = cursor;
            while cursor < atom.len() && atom[cursor].is_ascii_digit() {
                cursor += 1;
            }
            std::str::from_utf8(&atom[number_start..cursor])
                .ok()
                .and_then(|number| number.parse::<u8>().ok())
        } else {
            let Some(&first) = atom.get(cursor) else {
                continue;
            };
            let two_byte_symbol = atom.get(cursor..cursor + 2).is_some_and(|symbol| {
                (first.is_ascii_uppercase() && symbol[1].is_ascii_lowercase())
                    || matches!(symbol, b"se" | b"as")
            });
            let symbol_len = if two_byte_symbol { 2 } else { 1 };
            atom.get(cursor..cursor + symbol_len)
                .and_then(atomic_number)
        };

        if let Some(atomic_number @ 2..=63) = atomic_number {
            counts[atomic_number as usize] = counts[atomic_number as usize].saturating_add(1);
        }
    }

    counts
        .into_iter()
        .enumerate()
        .filter_map(|(atomic_number, count)| (count > 0).then_some((atomic_number as u8, count)))
        .collect()
}

/// Conservative aromatic/aliphatic element-count lower bounds for explicit
/// bracket atoms on the SMIRKS target side. Lowercase element symbols are
/// aromatic SMARTS atoms; uppercase symbols are aliphatic. Atomic-number,
/// wildcard, negated, recursive, and alternative queries are omitted because
/// they do not require one class unambiguously.
pub(super) type ElementCountSignature = Vec<(u8, u16)>;

pub(super) fn required_atom_class_counts_from_smirks(
    smirks: &str,
) -> (ElementCountSignature, ElementCountSignature) {
    fn atomic_number(symbol: &[u8]) -> Option<u8> {
        match symbol {
            b"B" | b"b" => Some(5),
            b"C" | b"c" => Some(6),
            b"N" | b"n" => Some(7),
            b"O" | b"o" => Some(8),
            b"F" => Some(9),
            b"Si" => Some(14),
            b"P" | b"p" => Some(15),
            b"S" | b"s" => Some(16),
            b"Cl" => Some(17),
            b"Fe" => Some(26),
            b"Cu" => Some(29),
            b"Zn" => Some(30),
            b"Se" | b"se" => Some(34),
            b"Br" => Some(35),
            b"Pd" => Some(46),
            b"Sn" => Some(50),
            b"Te" | b"te" => Some(52),
            b"I" => Some(53),
            _ => None,
        }
    }

    let lhs = match smirks.split_once(">>") {
        Some((lhs, _)) if !lhs.is_empty() => lhs.as_bytes(),
        _ => return (Vec::new(), Vec::new()),
    };
    let mut aromatic = [0u16; 64];
    let mut aliphatic = [0u16; 64];
    let mut i = 0;
    while i < lhs.len() {
        if lhs[i] != b'[' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let Some(relative_end) = lhs[start..].iter().position(|&byte| byte == b']') else {
            break;
        };
        let end = start + relative_end;
        let atom = &lhs[start..end];
        i = end + 1;

        if atom.is_empty()
            || atom.contains(&b',')
            || atom.contains(&b'$')
            || atom.first().is_some_and(|byte| matches!(byte, b'!' | b'*'))
        {
            continue;
        }
        let mut cursor = 0;
        while cursor < atom.len() && atom[cursor].is_ascii_digit() {
            cursor += 1;
        }
        let Some(&first) = atom.get(cursor) else {
            continue;
        };
        if first == b'#' {
            continue;
        }
        let two_byte_symbol = atom.get(cursor..cursor + 2).is_some_and(|symbol| {
            (first.is_ascii_uppercase() && symbol[1].is_ascii_lowercase())
                || matches!(symbol, b"se" | b"as")
        });
        let Some(atomic_number) = atom
            .get(cursor..cursor + if two_byte_symbol { 2 } else { 1 })
            .and_then(atomic_number)
            .filter(|atomic_number| (2..=63).contains(atomic_number))
        else {
            continue;
        };
        let counts = if first.is_ascii_lowercase() {
            &mut aromatic
        } else {
            &mut aliphatic
        };
        counts[atomic_number as usize] = counts[atomic_number as usize].saturating_add(1);
    }

    let sparse = |counts: [u16; 64]| {
        counts
            .into_iter()
            .enumerate()
            .filter_map(|(atomic_number, count)| {
                (count > 0).then_some((atomic_number as u8, count))
            })
            .collect()
    };
    (sparse(aromatic), sparse(aliphatic))
}

pub(super) fn bond_prefilter_atomic_number(atom: &[u8]) -> Option<u8> {
    fn atomic_number(symbol: &[u8]) -> Option<u8> {
        match symbol {
            b"B" | b"b" => Some(5),
            b"C" | b"c" => Some(6),
            b"N" | b"n" => Some(7),
            b"O" | b"o" => Some(8),
            b"F" => Some(9),
            b"Si" => Some(14),
            b"P" | b"p" => Some(15),
            b"S" | b"s" => Some(16),
            b"Cl" => Some(17),
            b"Fe" => Some(26),
            b"Cu" => Some(29),
            b"Zn" => Some(30),
            b"Se" | b"se" => Some(34),
            b"Br" => Some(35),
            b"Pd" => Some(46),
            b"Sn" => Some(50),
            b"Te" | b"te" => Some(52),
            b"I" => Some(53),
            _ => None,
        }
    }

    if atom.is_empty()
        || atom.contains(&b',')
        || atom.contains(&b'$')
        || atom.first().is_some_and(|byte| matches!(byte, b'!' | b'*'))
    {
        return None;
    }
    let mut cursor = 0;
    while cursor < atom.len() && atom[cursor].is_ascii_digit() {
        cursor += 1;
    }
    let atomic_number = if atom.get(cursor) == Some(&b'#') {
        cursor += 1;
        let number_start = cursor;
        while cursor < atom.len() && atom[cursor].is_ascii_digit() {
            cursor += 1;
        }
        std::str::from_utf8(&atom[number_start..cursor])
            .ok()
            .and_then(|number| number.parse::<u8>().ok())
    } else {
        let &first = atom.get(cursor)?;
        let two_byte_symbol = atom.get(cursor..cursor + 2).is_some_and(|symbol| {
            (first.is_ascii_uppercase() && symbol[1].is_ascii_lowercase())
                || matches!(symbol, b"se" | b"as")
        });
        atom.get(cursor..cursor + if two_byte_symbol { 2 } else { 1 })
            .and_then(atomic_number)
    };
    atomic_number.filter(|atomic_number| (2..=63).contains(atomic_number))
}

pub(super) fn bond_count_key(a: u8, b: u8) -> u16 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    ((lo as u16) << 6) | hi as u16
}

pub(crate) fn typed_bond_count_key(a: u8, b: u8, order: BondOrder) -> Option<u16> {
    let order_code = match order {
        BondOrder::Single | BondOrder::Up | BondOrder::Down => 1,
        BondOrder::Double => 2,
        BondOrder::Triple => 3,
        BondOrder::Quadruple => 4,
        BondOrder::Aromatic => 5,
        BondOrder::Zero
        | BondOrder::Dative
        | BondOrder::QueryAny
        | BondOrder::QuerySingleOrDouble
        | BondOrder::QuerySingleOrAromatic
        | BondOrder::QueryDoubleOrAromatic => return None,
    };
    Some((bond_count_key(a, b) << 3) | order_code)
}

/// Conservative connected-element-pair lower bounds for the SMIRKS target
/// side. Only bonds between consecutive unambiguous bracket atoms are counted.
/// Ring closures and bonds touching syntax this parser does not understand are
/// omitted rather than guessed.
pub(super) fn required_bond_counts_from_smirks(smirks: &str) -> Vec<(u16, u16)> {
    let lhs = match smirks.split_once(">>") {
        Some((lhs, _)) if !lhs.is_empty() => lhs.as_bytes(),
        _ => return Vec::new(),
    };
    let mut counts: FxHashMap<u16, u16> = FxHashMap::default();
    let mut branch_stack: Vec<Option<u8>> = Vec::new();
    let mut previous_atom: Option<u8> = None;
    let mut i = 0;
    while i < lhs.len() {
        match lhs[i] {
            b'[' => {
                let start = i + 1;
                let Some(relative_end) = lhs[start..].iter().position(|&byte| byte == b']') else {
                    break;
                };
                let end = start + relative_end;
                let atom = bond_prefilter_atomic_number(&lhs[start..end]);
                if let (Some(previous), Some(current)) = (previous_atom, atom) {
                    let count = counts.entry(bond_count_key(previous, current)).or_default();
                    *count = count.saturating_add(1);
                }
                previous_atom = atom;
                i = end + 1;
                continue;
            }
            b'(' => branch_stack.push(previous_atom),
            b')' => previous_atom = branch_stack.pop().flatten(),
            b'.' => {
                previous_atom = None;
                branch_stack.clear();
            }
            // Bare atoms are deliberately not interpreted. Clearing the
            // context prevents inventing a bond across an unparsed atom.
            byte if byte.is_ascii_alphabetic() => previous_atom = None,
            _ => {}
        }
        i += 1;
    }

    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_unstable_by_key(|&(key, _)| key);
    counts
}

/// Conservative element-pair + bond-order lower bounds for the SMIRKS target
/// side. Only a single explicit `-`, `=`, `#`, or `:` bond between two
/// unambiguous bracket atoms is counted. Implicit bonds, ring closures,
/// directional bonds, and compound SMARTS bond queries are skipped.
pub(super) fn required_typed_bond_counts_from_smirks(smirks: &str) -> Vec<(u16, u16)> {
    let lhs = match smirks.split_once(">>") {
        Some((lhs, _)) if !lhs.is_empty() => lhs.as_bytes(),
        _ => return Vec::new(),
    };
    let mut counts: FxHashMap<u16, u16> = FxHashMap::default();
    let mut branch_stack: Vec<Option<u8>> = Vec::new();
    let mut previous_atom: Option<u8> = None;
    let mut pending_order: Option<BondOrder> = None;
    let mut ambiguous_bond = false;
    let mut i = 0;
    while i < lhs.len() {
        match lhs[i] {
            b'[' => {
                let start = i + 1;
                let Some(relative_end) = lhs[start..].iter().position(|&byte| byte == b']') else {
                    break;
                };
                let end = start + relative_end;
                let atom = bond_prefilter_atomic_number(&lhs[start..end]);
                if !ambiguous_bond
                    && let (Some(previous), Some(current), Some(order)) =
                        (previous_atom, atom, pending_order)
                    && let Some(key) = typed_bond_count_key(previous, current, order)
                {
                    let count = counts.entry(key).or_default();
                    *count = count.saturating_add(1);
                }
                previous_atom = atom;
                pending_order = None;
                ambiguous_bond = false;
                i = end + 1;
                continue;
            }
            b'-' if !ambiguous_bond => pending_order = Some(BondOrder::Single),
            b'=' if !ambiguous_bond => pending_order = Some(BondOrder::Double),
            b'#' if !ambiguous_bond => pending_order = Some(BondOrder::Triple),
            b':' if !ambiguous_bond => pending_order = Some(BondOrder::Aromatic),
            b',' | b';' | b'&' | b'!' | b'~' | b'/' | b'\\' => {
                pending_order = None;
                ambiguous_bond = true;
            }
            b'(' => branch_stack.push(previous_atom),
            b')' => {
                previous_atom = branch_stack.pop().flatten();
                pending_order = None;
                ambiguous_bond = false;
            }
            b'.' => {
                previous_atom = None;
                branch_stack.clear();
                pending_order = None;
                ambiguous_bond = false;
            }
            // Ring-closure syntax is intentionally omitted. Clear a pending
            // explicit order so it cannot be misattributed to the next atom.
            b'0'..=b'9' | b'%' => {
                pending_order = None;
                ambiguous_bond = true;
            }
            // Bare atoms are deliberately not interpreted by this partial
            // parser; do not infer a bond across one.
            byte if byte.is_ascii_alphabetic() => {
                previous_atom = None;
                pending_order = None;
                ambiguous_bond = false;
            }
            _ => {}
        }
        i += 1;
    }

    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_unstable_by_key(|&(key, _)| key);
    counts
}

/// Conservative size of the top-level target-side query graph. Every
/// well-formed bracket atom and organic-subset bare atom contributes one atom;
/// every sequential/branch connection contributes one bond. Ring-closure
/// bonds are omitted because a partial parser must not guess their pairing.
pub(super) fn required_topology_size_from_smirks(smirks: &str) -> (u16, u16) {
    let lhs = match smirks.split_once(">>") {
        Some((lhs, _)) if !lhs.is_empty() => lhs.as_bytes(),
        _ => return (0, 0),
    };
    let mut atom_count = 0u16;
    let mut bond_count = 0u16;
    let mut branch_stack = Vec::new();
    let mut has_previous_atom = false;
    let mut i = 0;
    while i < lhs.len() {
        let atom_end = match lhs[i] {
            b'[' => {
                let start = i + 1;
                let Some(relative_end) = lhs[start..].iter().position(|&byte| byte == b']') else {
                    break;
                };
                Some(start + relative_end + 1)
            }
            b'*' | b'B' | b'C' | b'N' | b'O' | b'P' | b'S' | b'F' | b'I' | b'b' | b'c' | b'n'
            | b'o' | b'p' | b's' => {
                let two_byte = matches!(lhs[i], b'B' | b'C')
                    && lhs
                        .get(i + 1)
                        .is_some_and(|next| matches!(next, b'r' | b'l'));
                Some(i + if two_byte { 2 } else { 1 })
            }
            _ => None,
        };
        if let Some(end) = atom_end {
            atom_count = atom_count.saturating_add(1);
            if has_previous_atom {
                bond_count = bond_count.saturating_add(1);
            }
            has_previous_atom = true;
            i = end;
            continue;
        }

        match lhs[i] {
            b'(' => branch_stack.push(has_previous_atom),
            b')' => has_previous_atom = branch_stack.pop().unwrap_or(false),
            b'.' => {
                has_previous_atom = false;
                branch_stack.clear();
            }
            _ => {}
        }
        i += 1;
    }
    (atom_count, bond_count)
}

// ── Hash-atom ([#N]) wildcard: application-time compatibility compiler ──
//
// `chematic::rxn::run_reactants`/`parse_reaction` parse a SMIRKS through
// chematic-smiles's *SMILES* grammar (confirmed by reading
// chematic-smiles-0.10.0's `parser.rs` and chematic-rxn-0.10.0's
// `reaction.rs`/`transform.rs`), not the SMARTS grammar `parse_smarts`
// above uses. SMILES bracket atoms require a concrete element symbol, so a
// bare atomic-number primitive like `[#7:2]` ("any isotope of nitrogen,
// aromaticity unspecified" -- a real SMARTS wildcard, not a mistake in the
// extracted template) fails to parse there, even though `parse_smarts`
// happily accepts it at load time. This silently breaks every such
// template at *apply* time, in both directions (`apply_retro` and, via the
// same `RetroRule`s, `renkin-forward`'s prediction), while load-time
// validation reports success -- see Issue #88's investigation for the
// empirical confirmation. This is not fixed in chematic 0.11.0 either
// (the relevant parser/reaction code is byte-identical to 0.10.0); RENKIN
// implements this as an immediate application-time compatibility compiler
// rather than waiting on it. Whether `chematic-rxn` should grow a
// query-aware SMIRKS application path natively is a separate upstream
// capability question, tracked independently of this fix.
//
// **This is a compatibility layer, not a new logical template.** The
// checked-in extracted-template corpus stays at exactly one `RetroRule`
// per raw SMIRKS line -- `load_rules_from_file`'s return count, every
// `RetroRule::template_id`/`name`/`weight`, the ONNX template scorer's
// `n_rules` contract, and `index_rules_by_template_id` (candidate-pool
// export) are all unaffected. The expansion below only decides which
// concrete-element SMIRKS string(s) `apply_retro`/`renkin-forward` try
// *when actually running* a `[#N]`-bearing rule against a real molecule,
// and is computed lazily, cached by SMIRKS string (`apply_retro` is a
// search hot path -- see `apply_retro_call_count` -- so this must not
// re-run `chematic::rxn::parse_reaction` validation on every call).
//
// `#N` genuinely doesn't say whether the atom is aromatic, so this never
// guesses a single answer: every distinct `[#N]`/`[#N:map]` atom expands
// into every aromatic/aliphatic reading, and only readings that
// independently pass `chematic::rxn::parse_reaction` are kept. The LHS and
// RHS of `>>` are allowed to choose *independently* for the same
// atom-map -- an aromatization/dearomatization step is a real reaction
// class, not an error -- but a `[#N:m]` occurring more than once on the
// *same* side must agree with itself (it's the same query atom instance),
// and the same atom-map must resolve to the same *element* on both sides
// (only its aromaticity may differ). Anything this module can't safely
// reason about (a combined primitive, an inconsistent element, or a
// combinatorial space this large) is reported as a distinct, machine-
// readable [`HashAtomUnsupportedReason`] -- never silently left as the
// original, still-broken SMIRKS for `apply_retro` to fail on later.
