#include "resident_mode.h"
#include <iostream>
int main(){
    using saveborne::close_to_tray;
    if(!close_to_tray(true,true,false,false) || close_to_tray(true,false,false,false)
        || close_to_tray(false,true,false,false) || close_to_tray(true,true,true,false)
        || close_to_tray(true,true,false,true) || close_to_tray(true,true,true,true))return 1;
    std::cout<<"Close retains the tray only for normal sessions with a usable icon; Quit and Windows session shutdown exit. No windows or tray icon opened.\n";
}
