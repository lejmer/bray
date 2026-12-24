# Ryu

The cached powers of five in `standard-library/std/src/format/real_powers.bray`, and the way that
`standard-library/std/src/format/real_scaling.bray` composes other powers from them, derive from
[Ryu](https://github.com/ulfjack/ryu), Copyright 2018 Ulf Adams, under the included Boost Software License 1.0.

The referenced upstream Git blobs are `2bcd9e5d0b740839499b4cc1a4bd7440d5b7ee82` (`ryu/generic_128.c`) and
`6f66ba0637872ac4f12644663b111deba2b9efd0` (`ryu/generic_128.h`). The Bray port uses explicit non-overflowing limb
arithmetic.

The port leaves out the tables that correct the last two bits of a composed power. It rounds every power up instead. The
bounds in `real_scaling.bray` allow for that error.

The conversion to the shortest decimal is not part of Ryu. It follows Raffaello Giulietti's paper "The Schubfach way to
render doubles".
