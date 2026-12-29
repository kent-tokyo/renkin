//! Required atom/bond features and reaction family of the missing slots.

use super::*;

#[derive(Debug, Clone, Default)]
pub(super) struct AtomFeatureAccumulator {
    required_elements: BTreeSet<String>,
    excluded_elements: BTreeSet<String>,
    aromatic: Option<bool>,
    charge: Option<i8>,
    hcounts: BTreeSet<u8>,
    implicit_hcounts: BTreeSet<u8>,
    degree: Option<u8>,
    ring_membership: Option<bool>,
    ring_count: Option<u8>,
    valence: Option<u8>,
    hybridization: Option<u8>,
    isotope: Option<u16>,
    chirality: Option<u8>,
    has_not: bool,
    has_recursive: bool,
    /// A primitive kind this walker doesn't yet fold into a dedicated field
    /// (ring size/bond-count/total-connectivity queries) was present.
    has_unsummarized_primitive: bool,
    /// An `OR`'s branches disagreed on some scalar dimension (e.g. `[c,C]`:
    /// one branch is aromatic, the other isn't), or a branch contained
    /// NOT/recursive content -- either way that dimension represents
    /// alternative interpretations of the atom, not a simultaneous
    /// requirement, so it's left unset rather than arbitrarily committing
    /// to one branch's value.
    has_mixed_family_or: bool,
}

/// Whether `q` contains a `NOT` or recursive `$(...)` anywhere -- used to
/// decide if an OR branch is safe to walk normally even when
/// same-family, since a nested NOT/recursive still makes that branch
/// incompletely summarizable.
pub(super) fn contains_not_or_recursive(q: &AtomQuery) -> bool {
    match q {
        AtomQuery::Primitive(AtomPrimitive::Recursive(_)) => true,
        AtomQuery::Primitive(_) => false,
        AtomQuery::And(a, b) | AtomQuery::Or(a, b) => {
            contains_not_or_recursive(a) || contains_not_or_recursive(b)
        }
        AtomQuery::Not(_) => true,
    }
}

/// Sets `has_not`/`has_recursive` flags for everything under `q` without
/// touching any value field -- used for the branches of a mixed-family OR,
/// which must not contribute to `required_elements`/etc. but whose
/// incompleteness (NOT/recursive content) must still be reflected in
/// `summary_complete`.
pub(super) fn mark_incompleteness_flags_only(q: &AtomQuery, acc: &mut AtomFeatureAccumulator) {
    match q {
        AtomQuery::Primitive(AtomPrimitive::Recursive(_)) => acc.has_recursive = true,
        AtomQuery::Primitive(_) => {}
        AtomQuery::And(a, b) | AtomQuery::Or(a, b) => {
            mark_incompleteness_flags_only(a, acc);
            mark_incompleteness_flags_only(b, acc);
        }
        AtomQuery::Not(inner) => {
            acc.has_not = true;
            mark_incompleteness_flags_only(inner, acc);
        }
    }
}

pub(super) fn walk_atom_query(q: &AtomQuery, acc: &mut AtomFeatureAccumulator) {
    match q {
        AtomQuery::Primitive(p) => apply_atom_primitive(p, acc),
        AtomQuery::And(a, b) => {
            walk_atom_query(a, acc);
            walk_atom_query(b, acc);
        }
        AtomQuery::Or(a, b) => walk_or(a, b, acc),
        AtomQuery::Not(inner) => walk_not(inner, acc),
    }
}

/// An `OR`'s two branches are each walked independently into their own
/// accumulator, then merged into the shared one:
///
/// - Multi-valued (set) fields (`required_elements`, `excluded_elements`,
///   `hcounts`, `implicit_hcounts`) are always safe to union -- a set
///   already means "any of these", exactly what OR expresses.
/// - Single-valued fields (`aromatic`, `charge`, `degree`, ...) are only
///   kept when *both* branches agree on the same value (e.g. `[N,O]`:
///   both branches happen to be non-aromatic, so `aromatic = Some(false)`
///   is genuinely true regardless of which branch matches). When branches
///   disagree (e.g. `[c,C]` -- aromatic vs. aliphatic carbon, both
///   equally valid interpretations), that field is left unset rather than
///   arbitrarily committing to one branch's value, and `has_mixed_family_or`
///   marks the atom incomplete.
///
/// A branch containing `NOT`/recursive `$(...)` is never walked for values
/// at all (only its incompleteness flags propagate) -- a negated or
/// recursive alternative can't be safely reduced to a positive value to
/// compare for agreement.
pub(super) fn walk_or(a: &AtomQuery, b: &AtomQuery, acc: &mut AtomFeatureAccumulator) {
    if contains_not_or_recursive(a) || contains_not_or_recursive(b) {
        acc.has_mixed_family_or = true;
        mark_incompleteness_flags_only(a, acc);
        mark_incompleteness_flags_only(b, acc);
        return;
    }

    let mut acc_a = AtomFeatureAccumulator::default();
    walk_atom_query(a, &mut acc_a);
    let mut acc_b = AtomFeatureAccumulator::default();
    walk_atom_query(b, &mut acc_b);

    acc.required_elements
        .extend(acc_a.required_elements.iter().cloned());
    acc.required_elements
        .extend(acc_b.required_elements.iter().cloned());
    acc.excluded_elements
        .extend(acc_a.excluded_elements.iter().cloned());
    acc.excluded_elements
        .extend(acc_b.excluded_elements.iter().cloned());
    acc.hcounts.extend(acc_a.hcounts.iter().copied());
    acc.hcounts.extend(acc_b.hcounts.iter().copied());
    acc.implicit_hcounts
        .extend(acc_a.implicit_hcounts.iter().copied());
    acc.implicit_hcounts
        .extend(acc_b.implicit_hcounts.iter().copied());

    macro_rules! merge_scalar {
        ($field:ident) => {
            match (acc_a.$field, acc_b.$field) {
                (Some(x), Some(y)) if x == y => acc.$field = acc.$field.or(Some(x)),
                (None, None) => {}
                _ => acc.has_mixed_family_or = true,
            }
        };
    }
    merge_scalar!(aromatic);
    merge_scalar!(charge);
    merge_scalar!(degree);
    merge_scalar!(ring_membership);
    merge_scalar!(ring_count);
    merge_scalar!(valence);
    merge_scalar!(hybridization);
    merge_scalar!(isotope);
    merge_scalar!(chirality);

    acc.has_not = acc.has_not || acc_a.has_not || acc_b.has_not;
    acc.has_recursive = acc.has_recursive || acc_a.has_recursive || acc_b.has_recursive;
    acc.has_unsummarized_primitive = acc.has_unsummarized_primitive
        || acc_a.has_unsummarized_primitive
        || acc_b.has_unsummarized_primitive;
    acc.has_mixed_family_or =
        acc.has_mixed_family_or || acc_a.has_mixed_family_or || acc_b.has_mixed_family_or;
}

/// A `NOT` over a single element primitive is represented explicitly as an
/// exclusion (`excluded_elements`); any other NOT content (compound
/// expressions, non-element primitives) can't be safely reduced to a
/// positive field value, so it's left out of every field and flags the
/// atom incomplete instead.
pub(super) fn walk_not(inner: &AtomQuery, acc: &mut AtomFeatureAccumulator) {
    acc.has_not = true;
    match inner {
        AtomQuery::Primitive(AtomPrimitive::AtomicNum(n)) => {
            if let Some(sym) = Element::from_atomic_number(*n) {
                acc.excluded_elements.insert(sym.symbol().to_string());
                return;
            }
        }
        AtomQuery::Primitive(AtomPrimitive::Symbol(s)) => {
            acc.excluded_elements.insert(s.clone());
            return;
        }
        _ => {}
    }
    mark_incompleteness_flags_only(inner, acc);
    acc.has_unsummarized_primitive = true;
}

pub(super) fn apply_atom_primitive(p: &AtomPrimitive, acc: &mut AtomFeatureAccumulator) {
    match p {
        AtomPrimitive::AtomicNum(n) => {
            if let Some(sym) = Element::from_atomic_number(*n) {
                acc.required_elements.insert(sym.symbol().to_string());
            }
        }
        AtomPrimitive::Symbol(s) => {
            acc.required_elements.insert(s.clone());
        }
        AtomPrimitive::Aromatic(b) => acc.aromatic = Some(*b),
        AtomPrimitive::Charge(c) => acc.charge = Some(*c),
        AtomPrimitive::HCount(h) => {
            acc.hcounts.insert(*h);
        }
        AtomPrimitive::ImplicitHCount(h) => {
            acc.implicit_hcounts.insert(*h);
        }
        AtomPrimitive::Degree(d) => acc.degree = Some(*d),
        AtomPrimitive::RingMembership(b) => acc.ring_membership = Some(*b),
        AtomPrimitive::Valence(v) => acc.valence = Some(*v),
        AtomPrimitive::Hybridization(h) => acc.hybridization = Some(*h),
        AtomPrimitive::Isotope(i) => acc.isotope = Some(*i),
        AtomPrimitive::Chirality(c) => acc.chirality = Some(*c),
        AtomPrimitive::Wildcard => {}
        AtomPrimitive::Recursive(_) => acc.has_recursive = true,
        // Ring-size/bond-count/connectivity primitives don't yet have a
        // dedicated report field; recorded as "not fully summarized" rather
        // than silently dropped.
        AtomPrimitive::RingSize(_)
        | AtomPrimitive::MinRingSize(_)
        | AtomPrimitive::RingBondCount(_)
        | AtomPrimitive::TotalConnectivity(_)
        | AtomPrimitive::HeteroNeighborCount(_)
        | AtomPrimitive::AliphaticHeteroNeighborCount(_)
        | AtomPrimitive::HeavyDegree(_) => acc.has_unsummarized_primitive = true,
        AtomPrimitive::RingCount(n) => acc.ring_count = Some(*n),
    }
}

pub(super) fn format_hcount_constraint(prefix: &str, values: &BTreeSet<u8>) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    let joined = values
        .iter()
        .map(|h| format!("{prefix}{h}"))
        .collect::<Vec<_>>()
        .join(" or ");
    Some(joined)
}

/// Merges one atom's contribution to a cross-atom scalar summary field.
/// Two atoms *agreeing* on a dimension (or only one of them constraining it
/// at all) is safe to keep; two atoms independently requiring *different*
/// values for the same dimension can't be honestly collapsed into one field
/// (unlike an `OR`'s branches, these are simultaneous requirements on
/// distinct atoms, not alternative interpretations of one atom) -- so once a
/// conflict is seen the field is cleared and stays cleared, and the caller
/// must mark the summary incomplete.
pub(super) fn merge_cross_atom_scalar<T: PartialEq + Copy>(
    current: Option<T>,
    conflict: &mut bool,
    incoming: Option<T>,
) -> Option<T> {
    if *conflict {
        return None;
    }
    match (current, incoming) {
        (Some(x), Some(y)) if x == y => Some(x),
        (Some(_), Some(_)) => {
            *conflict = true;
            None
        }
        (None, Some(y)) => Some(y),
        (Some(x), None) => Some(x),
        (None, None) => None,
    }
}

/// Merge feature constraints across every atom in a (missing-partner) slot's
/// query into one best-effort summary. `query_smarts` on the caller's
/// [`HintMissingPartner`] remains the authoritative representation; this is
/// auxiliary.
pub(super) fn extract_required_features(query: &QueryMolecule) -> HintRequiredFeatures {
    let mut required_elements = BTreeSet::new();
    let mut excluded_elements = BTreeSet::new();
    let mut aromatic = None;
    let mut charge = None;
    let mut hcounts = BTreeSet::new();
    let mut implicit_hcounts = BTreeSet::new();
    let mut degree = None;
    let mut ring_membership = None;
    let mut ring_count = None;
    let mut valence = None;
    let mut hybridization = None;
    let mut isotope = None;
    let mut chirality = None;
    let mut summary_complete = true;

    let (mut aromatic_conflict, mut charge_conflict, mut degree_conflict) = (false, false, false);
    let (mut ring_membership_conflict, mut ring_count_conflict) = (false, false);
    let (mut valence_conflict, mut hybridization_conflict) = (false, false);
    let (mut isotope_conflict, mut chirality_conflict) = (false, false);

    for atom in &query.atoms {
        let mut acc = AtomFeatureAccumulator::default();
        walk_atom_query(&atom.query, &mut acc);
        required_elements.extend(acc.required_elements);
        excluded_elements.extend(acc.excluded_elements);
        aromatic = merge_cross_atom_scalar(aromatic, &mut aromatic_conflict, acc.aromatic);
        charge = merge_cross_atom_scalar(charge, &mut charge_conflict, acc.charge);
        hcounts.extend(acc.hcounts);
        implicit_hcounts.extend(acc.implicit_hcounts);
        degree = merge_cross_atom_scalar(degree, &mut degree_conflict, acc.degree);
        ring_membership = merge_cross_atom_scalar(
            ring_membership,
            &mut ring_membership_conflict,
            acc.ring_membership,
        );
        ring_count = merge_cross_atom_scalar(ring_count, &mut ring_count_conflict, acc.ring_count);
        valence = merge_cross_atom_scalar(valence, &mut valence_conflict, acc.valence);
        hybridization = merge_cross_atom_scalar(
            hybridization,
            &mut hybridization_conflict,
            acc.hybridization,
        );
        isotope = merge_cross_atom_scalar(isotope, &mut isotope_conflict, acc.isotope);
        chirality = merge_cross_atom_scalar(chirality, &mut chirality_conflict, acc.chirality);
        // `has_not` alone does NOT make an atom incomplete: a NOT over a
        // single element (`[!#6]`) is fully captured by
        // `excluded_elements`. Only a NOT/OR/recursive combination this
        // walker couldn't safely reduce to a field value does.
        if acc.has_recursive || acc.has_unsummarized_primitive || acc.has_mixed_family_or {
            summary_complete = false;
        }
    }
    if aromatic_conflict
        || charge_conflict
        || degree_conflict
        || ring_membership_conflict
        || ring_count_conflict
        || valence_conflict
        || hybridization_conflict
        || isotope_conflict
        || chirality_conflict
    {
        summary_complete = false;
    }
    // A slot spanning more than one atom, or with any bond between its
    // atoms, has topology (which atom carries which constraint, and how
    // the atoms connect) that a flat per-field union/merge cannot
    // represent -- see the `summary_complete` doc comment.
    if query.atoms.len() > 1 || !query.bonds.is_empty() {
        summary_complete = false;
    }

    let mut hydrogen_constraints = Vec::new();
    if let Some(s) = format_hcount_constraint("H", &hcounts) {
        hydrogen_constraints.push(s);
    }
    if let Some(s) = format_hcount_constraint("implicit H", &implicit_hcounts) {
        hydrogen_constraints.push(s);
    }

    HintRequiredFeatures {
        required_elements: required_elements.into_iter().collect(),
        excluded_elements: excluded_elements.into_iter().collect(),
        aromatic,
        charge,
        hydrogen_constraints,
        degree,
        ring_membership,
        ring_count,
        valence,
        hybridization,
        isotope,
        chirality,
        summary_complete,
    }
}

pub(super) fn describe_bond_order(q: &BondQuery) -> String {
    match q {
        BondQuery::Primitive(BondPrimitive::Single) => "single".to_string(),
        BondQuery::Primitive(BondPrimitive::Double) => "double".to_string(),
        BondQuery::Primitive(BondPrimitive::Triple) => "triple".to_string(),
        BondQuery::Primitive(BondPrimitive::Quadruple) => "quadruple".to_string(),
        BondQuery::Primitive(BondPrimitive::Aromatic) => "aromatic".to_string(),
        BondQuery::Primitive(BondPrimitive::Any) => "any".to_string(),
        BondQuery::Primitive(BondPrimitive::Ring) => "ring".to_string(),
        BondQuery::Primitive(BondPrimitive::Up) => "up".to_string(),
        BondQuery::Primitive(BondPrimitive::Down) => "down".to_string(),
        BondQuery::Primitive(BondPrimitive::DativeForward) => "dative_forward".to_string(),
        BondQuery::Primitive(BondPrimitive::DativeBackward) => "dative_backward".to_string(),
        BondQuery::Any => "any".to_string(),
        BondQuery::And(..) | BondQuery::Or(..) | BondQuery::Not(..) => "complex".to_string(),
    }
}

/// Like [`describe_bond_order`], but fails closed on a directional
/// `Up`/`Down` or dative bond whose orientation isn't trusted (see
/// [`mapped_bond_signature`]): reports `"directional_unspecified"` rather
/// than a possibly-wrong directional label. Every non-directional bond kind is
/// unaffected by `orientation_trusted`.
pub(super) fn describe_bond_order_for_hint(q: &BondQuery, orientation_trusted: bool) -> String {
    if !orientation_trusted
        && matches!(
            q,
            BondQuery::Primitive(BondPrimitive::Up)
                | BondQuery::Primitive(BondPrimitive::Down)
                | BondQuery::Primitive(BondPrimitive::DativeForward)
                | BondQuery::Primitive(BondPrimitive::DativeBackward)
        )
    {
        return "directional_unspecified".to_string();
    }
    describe_bond_order(q)
}

/// `(atom_map_a, atom_map_b)` (sorted low-to-high) -> (bond query,
/// orientation_trusted), over every mapped bond across all components on
/// one side of a reversed template.
///
/// Sorting the key doesn't renormalize a directional `BondPrimitive::Up`/
/// `Down` or dative query (`/`/`\`, `->`/`<-`) to match: if the
/// smaller atom-map number was the second atom in the original bond, the
/// direction is relative to the wrong left/right atom after sorting.
/// `orientation_trusted` is `false` exactly when that swap happened on a
/// directional bond, so callers can fail closed (never emit a possibly-
/// wrong directional label) instead of speculatively inverting it without a
/// confirmed-correct reference semantics to invert against --
/// `query_smarts`/`product_query_smarts` remain the authoritative
/// representation regardless.
pub(super) fn mapped_bond_signature(
    components: &[QuerySlot],
) -> BTreeMap<(u16, u16), (BondQuery, bool)> {
    let mut sig = BTreeMap::new();
    for comp in components {
        for bond in &comp.query.bonds {
            let a = comp.query.atoms[bond.atom1].atom_map;
            let b = comp.query.atoms[bond.atom2].atom_map;
            if let (Some(a), Some(b)) = (a, b) {
                let swapped = a > b;
                let key = if swapped { (b, a) } else { (a, b) };
                let is_directional = matches!(
                    bond.query,
                    BondQuery::Primitive(BondPrimitive::Up)
                        | BondQuery::Primitive(BondPrimitive::Down)
                        | BondQuery::Primitive(BondPrimitive::DativeForward)
                        | BondQuery::Primitive(BondPrimitive::DativeBackward)
                );
                let orientation_trusted = !(swapped && is_directional);
                sig.insert(key, (bond.query.clone(), orientation_trusted));
            }
        }
    }
    sig
}

pub(super) struct BondDelta {
    pub(super) formed: Vec<(u16, u16, BondQuery, bool)>,
    pub(super) broken: Vec<(u16, u16, BondQuery, bool)>,
    pub(super) order_changed: Vec<(u16, u16, BondQuery, bool)>,
}

/// Compare mapped bonds present on the forward-LHS (reactant) side against
/// the forward-RHS (product) side, keyed purely by atom-map number -- never
/// by calling `run_reactants`.
pub(super) fn compute_bond_delta(
    lhs_components: &[QuerySlot],
    rhs_components: &[QuerySlot],
) -> BondDelta {
    let lhs = mapped_bond_signature(lhs_components);
    let rhs = mapped_bond_signature(rhs_components);
    let mut formed = Vec::new();
    let mut broken = Vec::new();
    let mut order_changed = Vec::new();
    for (k, (v, trusted)) in &rhs {
        match lhs.get(k) {
            None => formed.push((k.0, k.1, v.clone(), *trusted)),
            Some((old, _)) if old != v => order_changed.push((k.0, k.1, v.clone(), *trusted)),
            _ => {}
        }
    }
    for (k, (v, trusted)) in &lhs {
        if !rhs.contains_key(k) {
            broken.push((k.0, k.1, v.clone(), *trusted));
        }
    }
    BondDelta {
        formed,
        broken,
        order_changed,
    }
}

pub(super) fn element_for_atom_map(components: &[QuerySlot], atom_map: u16) -> Option<String> {
    for comp in components {
        for atom in &comp.query.atoms {
            if atom.atom_map == Some(atom_map) {
                let mut acc = AtomFeatureAccumulator::default();
                walk_atom_query(&atom.query, &mut acc);
                if let Some(sym) = acc.required_elements.into_iter().next() {
                    return Some(sym);
                }
            }
        }
    }
    None
}

/// Conservative reaction-family label derived only from the bond-delta
/// signature or the rule's own name -- never an inferred named reaction.
pub(super) fn derive_reaction_family(
    rule_name: &str,
    lhs_components: &[QuerySlot],
    delta: &BondDelta,
) -> HintReactionFamily {
    if delta.formed.len() == 1 && delta.broken.is_empty() {
        let (a, b, _, _) = &delta.formed[0];
        let elem_a = element_for_atom_map(lhs_components, *a);
        let elem_b = element_for_atom_map(lhs_components, *b);
        if let (Some(elem_a), Some(elem_b)) = (elem_a, elem_b) {
            let mut pair = [elem_a, elem_b];
            pair.sort();
            return HintReactionFamily {
                label: format!("{}-{} bond formation", pair[0], pair[1]),
                basis: "derived_bond_delta".to_string(),
            };
        }
    }
    if delta.broken.len() == 1 && delta.formed.is_empty() {
        let (a, b, _, _) = &delta.broken[0];
        let elem_a = element_for_atom_map(lhs_components, *a);
        let elem_b = element_for_atom_map(lhs_components, *b);
        if let (Some(elem_a), Some(elem_b)) = (elem_a, elem_b) {
            let mut pair = [elem_a, elem_b];
            pair.sort();
            return HintReactionFamily {
                label: format!("{}-{} bond cleavage", pair[0], pair[1]),
                basis: "derived_bond_delta".to_string(),
            };
        }
    }
    HintReactionFamily {
        label: rule_name.replace(['_', '-'], " "),
        basis: "rule_name".to_string(),
    }
}

pub(super) fn hint_merge_key(
    known_slot_roles: &[String],
    missing_partner_smarts: &[String],
    delta: &BondDelta,
    product_query_smarts: &[String],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-hint-v1\0");

    let mut roles = known_slot_roles.to_vec();
    roles.sort();
    hash_string_sequence(&mut hasher, &roles);

    let mut missing = missing_partner_smarts.to_vec();
    missing.sort();
    hasher.update(b"\0missing\0");
    hash_string_sequence(&mut hasher, &missing);

    let mut bond_strs: Vec<String> = delta
        .formed
        .iter()
        .map(|(a, b, q, trusted)| format!("+{a}-{b}:{}", describe_bond_order_for_hint(q, *trusted)))
        .chain(delta.broken.iter().map(|(a, b, q, trusted)| {
            format!("-{a}-{b}:{}", describe_bond_order_for_hint(q, *trusted))
        }))
        .chain(delta.order_changed.iter().map(|(a, b, q, trusted)| {
            format!("~{a}-{b}:{}", describe_bond_order_for_hint(q, *trusted))
        }))
        .collect();
    bond_strs.sort();
    hasher.update(b"\0bonds\0");
    hash_string_sequence(&mut hasher, &bond_strs);

    let mut prods = product_query_smarts.to_vec();
    prods.sort();
    hasher.update(b"\0products\0");
    hash_string_sequence(&mut hasher, &prods);

    format!("sha256:{}", renkin::sha256_hex(hasher.finalize()))
}
