# ADR-0089: Skew is measured from driver to receiver, coupling beyond the fan-out
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** DRC-024 summed every track of a net, so a branch to an ESD part or a test point counted
  as skew, and the router lengthened the wrong member. DRC-037 accepted a pair coupled over 60 % of
  its length, counted with the fan-out at the pads, where the members cannot be coupled.
- **Decision:**
  - **Length** is the shortest way along the tracks between the two parts all members share that are
    farthest apart (`netlen::lengths`); without two shared parts, the longest way between two pads of
    each net. Vias count nothing. A member whose tracks do not join its ends makes DRC-024 UNKNOWN.
    A net with fewer than two pads on the board counts with all its tracks.
  - The router tunes and reports with the same function, and puts bumps only on that way.
  - **DRC-037** looks at the length farther than 1.8 mm from the net's pads and wants 90 %. Below
    50 % it is an error for a pair with a target impedance.
  - **DRC-037** also warns when one member changes layer more often than the other, and when two nets
    are named like a fast pair (USB, HDMI, Ethernet, PCIe, MIPI, LVDS and others) and nobody declared
    them. `AutoRoute` says the latter first in its notes. Names prove nothing, so nothing is declared
    from them.
  - **DRC-036:** on a tab or an exposed pad a hole that cuts the pad's edge is reported.
- **Consequences:**
  - The way through copper pours is not followed.
  - A pair with less than 2 mm beyond the fan-out has no coupled run to judge and passes DRC-037.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
