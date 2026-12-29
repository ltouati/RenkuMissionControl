// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include "desktop_window_match.h"

#include <cstdio>

#define CHECK(expr)                                                            \
	do {                                                                       \
		if (!(expr)) {                                                         \
			std::fprintf(stderr, "FAIL at %s:%d: %s\n", __FILE__, __LINE__,    \
				#expr);                                                        \
			return 1;                                                          \
		}                                                                      \
	} while (0)

int
main()
{
	using renku_mc::is_desktop_window_attrs;
	using renku_mc::kDesktopWindowFeel;

	// Localized Tracker BDeskWindow (kDesktopWindowFeel = 1024) must match in all locales.
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, "Desktop"));
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, "Bureau"));
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, "Schreibtisch"));
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, "Escritorio"));
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, ""));
	CHECK(is_desktop_window_attrs(kDesktopWindowFeel, 0.0f, 0.0f, nullptr));

	// Legacy/fallback borderless English Desktop window without feel bit still matches.
	CHECK(is_desktop_window_attrs(0u, 0.0f, 0.0f, "Desktop"));

	// Normal Tracker folder windows (titled "Desktop" or "Bureau") have a tab/border and
	// B_NORMAL_WINDOW_FEEL (0) — must NOT be mistaken for the wallpaper desktop window.
	CHECK(!is_desktop_window_attrs(0u, 21.0f, 5.0f, "Desktop"));
	CHECK(!is_desktop_window_attrs(0u, 21.0f, 5.0f, "Bureau"));

	// Other borderless normal/floating windows must NOT match.
	CHECK(!is_desktop_window_attrs(0u, 0.0f, 0.0f, "Terminal"));
	CHECK(!is_desktop_window_attrs(0u, 0.0f, 0.0f, "Bureau"));
	CHECK(!is_desktop_window_attrs(0u, 0.0f, 0.0f, nullptr));
	CHECK(!is_desktop_window_attrs(1025u, 0.0f, 0.0f, "Menu"));

	std::printf("OK: all desktop_window_match tests passed\n");
	return 0;
}
