/// Divides without a loop. In: r0 the dividend, r1 the negated divisor, r3 the divisor's leading zeros, r2 the divisor
/// shifted left by them. Out: the quotient in r0. Changes r1 to r3 not beyond that, and the flags.
///
/// `RECIPROCALS` gives six bits of 2^32 / divisor. Each `mul` and `umlal` squares what is missing and never passes it, so
/// after three rounds r2 is the largest word whose product with the divisor is at most 2^32, for every divisor. The high
/// word of its product with the dividend is then the quotient or one less, which the remainder shows.
///
/// The table lies `$table` bytes from 64 before the address that `pc` reads as.
macro_rules! divide_by_reciprocal {
    ($table:literal, $correct:expr) => {
        concat!(
            "add r2, pc, r2, lsr #25\n",
            "ldrb r2, [r2, #", $table, "]\n",
            "rsb r3, r3, #31\n",
            "lsl r2, r2, #24\n",
            "lsr r2, r2, r3\n",
            "mul r3, r1, r2\n",
            "umlal r3, r2, r2, r3\n",
            "mul r3, r1, r2\n",
            "umlal r3, r2, r2, r3\n",
            "mul r3, r1, r2\n",
            "umlal r3, r2, r2, r3\n",
            "umull r3, r2, r2, r0\n",
            "mla r3, r2, r1, r0\n",
            "cmn r3, r1\n",
            $correct,
        )
    };
}

/// 2^14 / (64 + place + 1), for a divisor whose top seven bits are 64 + place.
macro_rules! reciprocals {
    () => {
        concat!(
            ".byte 252, 248, 244, 240, 237, 234, 230, 227, 224, 221, 218, 215, 212, 210, 207, 204\n",
            ".byte 202, 199, 197, 195, 192, 190, 188, 186, 184, 182, 180, 178, 176, 174, 172, 170\n",
            ".byte 168, 167, 165, 163, 162, 160, 159, 157, 156, 154, 153, 151, 150, 148, 147, 146\n",
            ".byte 144, 143, 142, 141, 140, 138, 137, 136, 135, 134, 133, 132, 131, 130, 129, 128\n",
        )
    };
}
