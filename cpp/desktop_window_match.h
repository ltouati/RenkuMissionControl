// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#ifndef RENKU_MISSION_CONTROL_DESKTOP_WINDOW_MATCH_H
#define RENKU_MISSION_CONTROL_DESKTOP_WINDOW_MATCH_H

#include <cstdint>
#include <cstring>

namespace renku_mc {

// Matches kDesktopWindowFeel in RenkuOS/Haiku headers/private/interface/WindowPrivate.h.
static constexpr uint32_t kDesktopWindowFeel = 1024u;

static inline bool
is_desktop_window_attrs(uint32_t feel, float tab_height, float border_size,
	const char* name)
{
	// Tracker's BDeskWindow always uses kDesktopWindowFeel (1024), regardless of
	// the localized window title ("Desktop", "Bureau", "Schreibtisch", etc.).
	if (feel == kDesktopWindowFeel)
		return true;
	return tab_height <= 0.0f && border_size <= 0.0f
		&& name != nullptr && std::strcmp(name, "Desktop") == 0;
}

} // namespace renku_mc

#endif // RENKU_MISSION_CONTROL_DESKTOP_WINDOW_MATCH_H
