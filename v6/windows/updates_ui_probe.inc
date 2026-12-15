// Opt-in app-owned XAML checks. Uses only synthetic byte counters and cancellation.
fire_and_forget probe_updates(){
    const auto lifetime=get_strong();int stage=1;bool complete=false;update_probe_checkpoint(1);
    try{
        // Use the real isolated shell: normal close preparation needs its
        // navigation focus target. A bare Window is not an app shutdown test.
        build_window();
        update_probe_checkpoint(2);
        window_.Title(L"Saveborne · Synthetic updater check");
        struct LeftMonitor{bool found=false;RECT work{};} left;
        EnumDisplayMonitors(nullptr,nullptr,+[](HMONITOR monitor,HDC,LPRECT,LPARAM context)->BOOL{auto& selected=*reinterpret_cast<LeftMonitor*>(context);MONITORINFO info{sizeof(info)};if(GetMonitorInfoW(monitor,&info) && (!selected.found || info.rcWork.left<selected.work.left)){selected.found=true;selected.work=info.rcWork;}return TRUE;},reinterpret_cast<LPARAM>(&left));
        if(!left.found)throw_hresult(E_FAIL);
        update_probe_checkpoint(3);
        window_.AppWindow().MoveAndResize({static_cast<int>(left.work.left+24),static_cast<int>(left.work.top+24),620,240});window_.Activate();
        update_probe_checkpoint(4);
        const apartment_context ui;open_updates();auto state=update_view_;
        update_probe_checkpoint(5);
        stage=2;if(!state || !state->active || state->busy || !state->action || !state->installer.empty())throw_hresult(E_FAIL);
        const auto bounds=state->window.AppWindow().Position();if(bounds.X<left.work.left || bounds.X>=left.work.right || bounds.Y<left.work.top || bounds.Y>=left.work.bottom)throw_hresult(E_FAIL);
        // Even a synthetic click on Check must never issue an HTTP request.
        run_update(state);if(update_busy_ || state->busy || state->cancellation)throw_hresult(E_FAIL);
        state->action.IsEnabled(false);
        state->cancellation=std::shared_ptr<void>(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);
        state->busy=true;state->progress.total.store(4096);state->progress.bytes.store(2048);state->cancel.Content(box_value(L"Cancel"));state->timer.Start();
        stage=3;co_await resume_after(std::chrono::milliseconds(300));co_await ui;
        update_probe_checkpoint(6);
        if(state->bar.IsIndeterminate() || state->bar.Value()!=50 || state->percent.Text()!=L"50%")throw_hresult(E_FAIL);
        wchar_t inspect[2]{};
        if(GetEnvironmentVariableW(L"SAVEBORNE_UPDATE_UI_INSPECT",inspect,2)==1 && inspect[0]==L'1'){
            // Bounded observation interval for the authorized desktop tool.
            co_await resume_after(std::chrono::seconds(40));co_await ui;
        }
        const auto invoke=[](FrameworkElement element){Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(element).GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();};
        // A transfer can have all bytes before verification finishes. Cancel
        // must remain visible instead of the next timer tick replacing it.
        state->progress.bytes.store(4096);
        stage=4;update_probe_checkpoint(7);invoke(state->cancel);update_probe_checkpoint(8);co_await resume_after(std::chrono::milliseconds(250));co_await ui;
        if(!saveborne_cloud_cancel_requested(state->cancellation.get()) || state->cancel.IsEnabled() || state->status.Text()!=L"Cancelling…")throw_hresult(E_FAIL);
        state->busy=false;state->timer.Stop();state->cancel.IsEnabled(true);state->cancel.Content(box_value(L"Close"));
        stage=5;update_probe_checkpoint(9);invoke(state->cancel);update_probe_checkpoint(10);co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        if(state->active || state->window || update_view_)throw_hresult(E_FAIL);
        stage=6;update_probe_checkpoint(11);open_updates();if(!update_view_ || !update_view_->active)throw_hresult(E_FAIL);
        const auto reopened=update_view_;
        const auto content=reopened->window.Content().as<ScrollViewer>().Content().as<StackPanel>();
        for(const auto& child:content.Children())if(const auto panel=child.try_as<Expander>())panel.IsExpanded(true);
        co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        stage=7;update_probe_checkpoint(16);if(!reopened->action.Focus(FocusState::Programmatic))throw_hresult(E_FAIL);
        reopened->window.Close();co_await resume_after(std::chrono::milliseconds(80));co_await ui;
        update_probe_checkpoint(17);
        if(update_view_ || update_busy_ || update_installing_)throw_hresult(E_FAIL);
        update_probe_checkpoint(12);complete=true;
    }catch(...){update_probe_checkpoint(500+stage);}
    const auto outcome=complete?0:500+stage;update_probe_checkpoint(13);prepare_window_close();update_probe_checkpoint(14);try{window_.Close();}catch(...){}update_probe_checkpoint(15);startup_error=outcome;Exit();
}
