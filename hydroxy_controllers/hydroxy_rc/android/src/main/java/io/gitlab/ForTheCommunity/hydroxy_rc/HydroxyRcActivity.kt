package io.gitlab.ForTheCommunity.hydroxy_rc

import dev.rune.RuneActivity

/**
 * Android host Activity for Hydroxy RC (remote controller for HydroxyTorrent Daemon).
 *
 * All surface lifecycle, edge-to-edge safe areas, IME input, deep-link forwarding
 * (`magnet:` / `.torrent`), document picking, and clipboard integration are handled
 * directly by [RuneActivity] with zero AndroidX dependencies.
 */
class HydroxyRcActivity : RuneActivity()
