#pragma once
#include <Windows.h>
#include <filesystem>
#include <string>
#include <vector>
namespace saveborne {
struct GameCommand {
    // Directly spawned trees only. Existing-service/Steam URL handoff requires
    // a separate session provider before it may authorize post-game sync.
    std::filesystem::path executable,working_directory;
    std::vector<std::wstring> arguments;
    bool hide_window=false;
};
enum class GameTreeState {not_started,active,exited,inspection_failed};
struct GameTreeObservation {GameTreeState state;bool root_exited;DWORD root_exit_code;};
// CRT quoting only, never shell interpolation. Throws on embedded NUL or oversize.
std::wstring game_command_line(const GameCommand& command);
DWORD inspect_game_program(const std::filesystem::path&,const std::filesystem::path&) noexcept;
class OwnedGameSession final {
public:
    OwnedGameSession()=default;
    ~OwnedGameSession(); // Releases tracking, never kills a running game.
    OwnedGameSession(const OwnedGameSession&)=delete;
    OwnedGameSession& operator=(const OwnedGameSession&)=delete;
    bool start(const GameCommand& command) noexcept;
    GameTreeObservation wait(DWORD timeout_ms) noexcept;
    DWORD root_pid() const noexcept {return pid_;}
    DWORD last_start_error() const noexcept{return last_error_;}
private:
    HANDLE job_=nullptr,port_=nullptr,process_=nullptr;
    DWORD pid_=0;
    DWORD last_error_=0;
    bool started_=false;
};
}
