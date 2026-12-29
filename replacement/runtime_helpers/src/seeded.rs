/// One template line, and the line the `mutants` image has in its place.
#[cfg(not(feature = "mutants"))]
macro_rules! seeded {
    ($owned:literal, $mutant:literal) => {
        $owned
    };
}
#[cfg(feature = "mutants")]
macro_rules! seeded {
    ($owned:literal, $mutant:literal) => {
        $mutant
    };
}
