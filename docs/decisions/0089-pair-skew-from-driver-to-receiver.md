# ADR-0089: Skew is measured from driver to receiver, coupling beyond the fan-out
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** DRC-024 summed every track of a net, so a branch to an ESD part or a test point counted
  as skew, and the router lengthened the wrong member. DRC-037 accepted a pair coupled over 60 % of
  its length, counted with the fan-out at the pads, where the members cannot be coupled.
- **Decision:**
  - **Length** is the shortest way along the tracks between the two parts all members share that are
    farthest apart (`netlen::lengths`); without two shared parts, the longest way between two pads of
    each net. A layer change adds the depth between the two layers. A member whose tracks do not join its ends makes DRC-024 UNKNOWN.
    A net with fewer than two pads on the board counts with all its tracks.
  - The router tunes and reports with the same function, and puts bumps only on that way.
  - **DRC-037** looks at the length farther than 1.8 mm from the net's pads and wants 90 %. Below
    85 %, or with a stretch of more than 2.5 mm alone, it is an error for a pair with a target
    impedance. The data lines of USB 2.0 are judged by the stretch alone, up to 10 mm: their edges take
    500 ps or more, so the breakout to an ESD part and a connector does no harm.
  - **DRC-037** also reports a pair whose members change layer unequally often, or in vias that are
    not side by side: an error with a target impedance. The router couples a pair on one layer, but a
    pair it has to route as two single nets may break this, and is then reported.
  - **DRC-037** warns about another signal that runs more than 5 mm along a pair nearer than three
    times the distance to its plane, five times between a transmit and a receive pair. The router
    does not keep that distance by itself: a net class with that clearance does.
  - **DRC-026** is UNKNOWN on a layer with no pour next to it: the formulas assume a plane.
  - **DRC-037** also warns when two nets
    are named like a fast pair (USB, HDMI, Ethernet, PCIe, MIPI, LVDS and others) and nobody declared
    them. `AutoRoute` says the latter first in its notes. Names prove nothing, so nothing is declared
    from them.
  - **DRC-036:** on a tab or an exposed pad a hole that cuts the pad's edge is reported.
- **Consequences:**
  - The way through copper pours is not followed.
  - A pair with less than 2 mm beyond the fan-out has no coupled run to judge and passes DRC-037.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
