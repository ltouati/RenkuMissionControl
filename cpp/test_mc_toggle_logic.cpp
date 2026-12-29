// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include "mc_toggle_logic.h"

#include <cstdio>
#include <cstring>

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
	using renku_mc::build_pid_file_path;
	using renku_mc::parse_pid_text;
	using renku_mc::resolve_app_binary;
	using renku_mc::should_fast_toggle;

	int32_t pid = 0;

	// Valid PID payloads
	CHECK(parse_pid_text("4242\n", 5, &pid) && pid == 4242);
	CHECK(parse_pid_text("  11 \r\n", 7, &pid) && pid == 11);
	CHECK(parse_pid_text("2147483647", 10, &pid) && pid == 2147483647);

	// Invalid, system, overflowing, or malformed payloads must be rejected
	CHECK(!parse_pid_text(nullptr, 4, &pid));
	CHECK(!parse_pid_text("1234", 4, nullptr));
	CHECK(!parse_pid_text("", 0, &pid));
	CHECK(!parse_pid_text("   \n", 4, &pid));
	CHECK(!parse_pid_text("0\n", 2, &pid));
	CHECK(!parse_pid_text("10\n", 3, &pid));
	CHECK(!parse_pid_text("-42\n", 4, &pid));
	CHECK(!parse_pid_text("+42\n", 4, &pid));
	CHECK(!parse_pid_text("42abc\n", 6, &pid));
	CHECK(!parse_pid_text("42 43\n", 6, &pid));
	CHECK(!parse_pid_text("2147483648\n", 11, &pid));
	CHECK(!parse_pid_text("99999999999999999\n", 18, &pid));

	// Fast-toggle guard
	const char* bare_argv[] = { "/boot/system/bin/mc-toggle" };
	const char* flag_argv[] = { "/boot/system/bin/mc-toggle", "--quit" };
	CHECK(should_fast_toggle(1, bare_argv));
	CHECK(!should_fast_toggle(2, flag_argv));

	// PID file path normalization
	CHECK(build_pid_file_path(nullptr)
		== "/boot/home/config/cache/RenkuMissionControl/overlay.pid");
	CHECK(build_pid_file_path("")
		== "/boot/home/config/cache/RenkuMissionControl/overlay.pid");
	CHECK(build_pid_file_path("relative/path")
		== "/boot/home/config/cache/RenkuMissionControl/overlay.pid");
	CHECK(build_pid_file_path("/boot/home/")
		== "/boot/home/config/cache/RenkuMissionControl/overlay.pid");
	CHECK(build_pid_file_path("/custom/user")
		== "/custom/user/config/cache/RenkuMissionControl/overlay.pid");

	// App binary resolution prefers user override if executable
	CHECK(resolve_app_binary("/boot/home", [](const std::string& p) {
		return p == "/boot/home/config/apps/MissionControl";
	}) == "/boot/home/config/apps/MissionControl");
	CHECK(resolve_app_binary("/boot/home", [](const std::string&) {
		return false;
	}) == "/boot/system/apps/MissionControl");

	std::printf("OK: all mc_toggle_logic tests passed\n");
	return 0;
}
