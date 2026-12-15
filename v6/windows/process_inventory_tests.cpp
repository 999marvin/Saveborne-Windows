#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include "process_inventory.h"
#include <iostream>
#include <chrono>
#include <filesystem>
#include <stdexcept>

void require(bool condition) {if(!condition) throw std::runtime_error("Process guard regression failed");}
int main() {
    using namespace saveborne;
    try {
        const auto start=std::chrono::steady_clock::now();
        const auto live=take_process_inventory();require(live.complete);
        std::wstring image(32768,L'\0');const auto size=GetModuleFileNameW(nullptr,image.data(),static_cast<DWORD>(image.size()));
        require(size>0 && size<image.size());image.resize(size);
        const auto self=evaluate_process_guard(live,L"custom:fixture",L"Synthetic",image);
        require(self.decision==ProcessDecision::running && self.pid==GetCurrentProcessId());
        require(evaluate_process_guard(live,L"custom:fixture",L"Synthetic").decision==ProcessDecision::binding_required);
        ProcessInventory incomplete;require(evaluate_process_guard(incomplete,L"cemu:fixture",L"Cemu").decision==ProcessDecision::incomplete);
        ProcessInventory fixture{true,{{42,L"CEMU.EXE"},{43,L"editor-with-cemu.exe-in-name.exe"}}};
        const auto hit=evaluate_process_guard(fixture,L"cemu:fixture",L"Cemu");require(hit.decision==ProcessDecision::running && hit.pid==42);
        fixture.processes.erase(fixture.processes.begin());
        require(evaluate_process_guard(fixture,L"cemu:fixture",L"Cemu").decision==ProcessDecision::closed);
        const auto elapsed=std::chrono::duration<double,std::milli>(std::chrono::steady_clock::now()-start).count();
        std::cout << "Native process guard regressions passed; on-demand snapshot/check " << elapsed << " ms.\n";
        return 0;
    } catch(...) {std::cerr << "Native process guard regression failed.\n";return 1;}
}
