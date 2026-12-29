// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT
//
// Ultra-lightweight (~15 KB) native Haiku trigger binary for F3 / Ctrl+Up.
// Sends 'MCtg' directly to a running MissionControl daemon via BRoster +
// BMessenger (~1-2 ms, zero GPUI/Vulkan startup) and falls back to execv() of
// MissionControl if no daemon is running or if extra CLI flags were supplied.

#include "mc_toggle_logic.h"

#include <List.h>
#include <Message.h>
#include <Messenger.h>
#include <OS.h>
#include <Roster.h>

#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {

constexpr bigtime_t kSendTimeoutUs = 250000;

int32_t
read_pid_hint(const std::string& path)
{
	int fd = ::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
	if (fd < 0)
		return 0;

	struct stat st;
	if (::fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)
		|| st.st_size <= 0 || st.st_size > 32) {
		::close(fd);
		return 0;
	}

	char buf[32];
	ssize_t n = ::read(fd, buf, sizeof(buf));
	::close(fd);
	if (n <= 0)
		return 0;

	int32_t pid = 0;
	if (!renku_mc::parse_pid_text(buf, static_cast<size_t>(n), &pid))
		return 0;
	return pid;
}

bool
is_mission_control_team(team_id team)
{
	if (team <= 10 || be_roster == nullptr)
		return false;
	app_info info;
	if (be_roster->GetRunningAppInfo(team, &info) != B_OK)
		return false;
	return std::strcmp(info.signature, renku_mc::kMissionControlSignature) == 0;
}

bool
send_toggle_to_team(team_id target_team)
{
	BMessenger target(nullptr, target_team);
	if (!target.IsValid())
		return false;
	BMessage msg(renku_mc::kMsgToggle);
	return target.SendMessage(&msg, static_cast<BHandler*>(nullptr),
		kSendTimeoutUs) == B_OK;
}

bool
try_fast_toggle(const char* home_env)
{
	if (be_roster == nullptr)
		return false;

	thread_info ti;
	team_id self_team = -1;
	if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
		self_team = ti.team;

	const std::string pid_path = renku_mc::build_pid_file_path(home_env);
	const int32_t pid_hint = read_pid_hint(pid_path);
	if (pid_hint > 10 && static_cast<team_id>(pid_hint) != self_team
		&& is_mission_control_team(static_cast<team_id>(pid_hint))
		&& send_toggle_to_team(static_cast<team_id>(pid_hint))) {
		return true;
	}

	BList teams;
	be_roster->GetAppList(renku_mc::kMissionControlSignature, &teams);
	for (int32 i = 0; i < teams.CountItems(); i++) {
		team_id target_team = static_cast<team_id>(
			reinterpret_cast<intptr_t>(teams.ItemAt(i)));
		if (target_team <= 10 || target_team == self_team)
			continue;
		if (send_toggle_to_team(target_team))
			return true;
	}
	return false;
}

bool
is_executable_file(const std::string& path)
{
	struct stat st;
	return ::stat(path.c_str(), &st) == 0 && S_ISREG(st.st_mode)
		&& ::access(path.c_str(), X_OK) == 0;
}

} // namespace

int
main(int argc, char** argv)
{
	const char* home_env = std::getenv("HOME");
	if (renku_mc::should_fast_toggle(argc, argv)) {
		if (try_fast_toggle(home_env))
			return 0;
	}

	const std::string app_bin =
		renku_mc::resolve_app_binary(home_env, is_executable_file);
	std::vector<char*> exec_argv;
	exec_argv.reserve(static_cast<size_t>(argc) + 1);
	exec_argv.push_back(const_cast<char*>(app_bin.c_str()));
	for (int i = 1; i < argc; i++)
		exec_argv.push_back(argv[i]);
	exec_argv.push_back(nullptr);

	::execv(app_bin.c_str(), exec_argv.data());
	std::fprintf(stderr, "mc-toggle: failed to exec %s: %s\n",
		app_bin.c_str(), std::strerror(errno));
	return 127;
}
