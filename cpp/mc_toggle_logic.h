// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#ifndef RENKU_MC_TOGGLE_LOGIC_H
#define RENKU_MC_TOGGLE_LOGIC_H

#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>

namespace renku_mc {

inline constexpr const char* kMissionControlSignature =
	"application/x-vnd.RenkuOS-MissionControl";
inline constexpr uint32_t kMsgToggle = 0x4D437467u; // 'MCtg'
inline constexpr const char* kDefaultHomeDir = "/boot/home";
inline constexpr const char* kSystemMissionControlBin =
	"/boot/system/apps/MissionControl";
inline constexpr const char* kPidRelPath =
	"/config/cache/RenkuMissionControl/overlay.pid";
inline constexpr const char* kUserAppRelPath =
	"/config/apps/MissionControl";

/// Parses an ASCII PID file payload into a verified userland team ID (> 10).
/// Rejects empty strings, leading signs, trailing junk, system PIDs <= 10, and
/// 32-bit signed integer overflow.
inline bool
parse_pid_text(const char* text, size_t len, int32_t* out_pid)
{
	if (text == nullptr || out_pid == nullptr || len == 0)
		return false;

	size_t i = 0;
	while (i < len && (text[i] == ' ' || text[i] == '\t' || text[i] == '\r'
		|| text[i] == '\n')) {
		i++;
	}
	if (i >= len || text[i] < '0' || text[i] > '9')
		return false;

	int64_t val = 0;
	while (i < len && text[i] >= '0' && text[i] <= '9') {
		val = val * 10 + (text[i] - '0');
		if (val > static_cast<int64_t>(std::numeric_limits<int32_t>::max()))
			return false;
		i++;
	}
	while (i < len && (text[i] == ' ' || text[i] == '\t' || text[i] == '\r'
		|| text[i] == '\n')) {
		i++;
	}
	if (i != len || val <= 10)
		return false;

	*out_pid = static_cast<int32_t>(val);
	return true;
}

/// Returns true only for a bare toggle invocation (`mc-toggle` with no flags).
/// Any CLI arguments bypass fast toggle so `MissionControl` handles them.
inline bool
should_fast_toggle(int argc, const char* const* argv)
{
	(void)argv;
	return argc <= 1;
}

inline std::string
normalized_home(const char* home_env)
{
	if (home_env == nullptr || home_env[0] != '/')
		return kDefaultHomeDir;
	std::string home(home_env);
	while (home.size() > 1 && home.back() == '/')
		home.pop_back();
	return home;
}

inline std::string
build_pid_file_path(const char* home_env)
{
	return normalized_home(home_env) + kPidRelPath;
}

template <typename IsExecFn>
inline std::string
resolve_app_binary(const char* home_env, IsExecFn&& is_executable)
{
	std::string user_bin = normalized_home(home_env) + kUserAppRelPath;
	if (is_executable(user_bin))
		return user_bin;
	return kSystemMissionControlBin;
}

} // namespace renku_mc

#endif // RENKU_MC_TOGGLE_LOGIC_H
