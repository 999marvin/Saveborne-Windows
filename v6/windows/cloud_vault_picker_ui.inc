struct CloudVaultPicker {
    ContentDialog dialog;ListView choices;Button more;
    Windows::Data::Json::JsonArray rows;
    std::shared_ptr<bool> more_requested=std::make_shared<bool>(false);
};
CloudVaultPicker make_cloud_vault_picker(Windows::Data::Json::JsonArray rows,bool has_more){
    CloudVaultPicker picker;picker.rows=Windows::Data::Json::JsonArray::Parse(rows.Stringify());
    picker.dialog.XamlRoot(window_.Content().XamlRoot());picker.dialog.Title(box_value(L"Choose your Saveborne vault"));picker.dialog.PrimaryButtonText(L"Use this vault");picker.dialog.IsPrimaryButtonEnabled(false);picker.dialog.SecondaryButtonText(L"Create a new vault…");picker.dialog.CloseButtonText(L"Cancel");picker.dialog.DefaultButton(ContentDialogButton::Close);
    StackPanel content;content.Spacing(14);content.MinWidth(340);content.MaxWidth(520);
    content.Children().Append(label(L"Choose the same vault on your desktop and handheld. Saveborne authenticates its history with this device's recovery key before selecting it. No game saves are restored during setup.",14));
    picker.choices.SelectionMode(ListViewSelectionMode::Single);picker.choices.MaxHeight(300);picker.choices.ItemContainerTransitions(nullptr);Automation::AutomationProperties::SetName(picker.choices,L"Available Saveborne vaults");
    for(const auto& item:picker.rows){const auto row=item.GetObject();StackPanel entry;entry.Spacing(3);entry.Margin(Thickness{4,5,4,5});entry.Children().Append(label(row.GetNamedString(L"name").c_str(),16));const auto status=row.GetNamedString(L"status");entry.Children().Append(label(status==L"prepared"?L"Unfinished setup · resume safely":status==L"created"?L"New vault · ready to use":status==L"selected"?L"Current vault":L"Saveborne vault",13));picker.choices.Items().Append(entry);}
    if(picker.rows.Size())content.Children().Append(picker.choices);else content.Children().Append(label(L"No Saveborne vaults were found in this account. Create one here, or cancel and choose another Google account.",14));
    const auto weak_dialog=winrt::make_weak(picker.dialog);const auto weak_choices=winrt::make_weak(picker.choices);
    picker.choices.SelectionChanged([weak_dialog,weak_choices,items=picker.rows](auto const&,auto const&){const auto dialog=weak_dialog.get();const auto choices=weak_choices.get();if(!dialog || !choices)return;const auto index=choices.SelectedIndex();dialog.IsPrimaryButtonEnabled(index>=0);if(index>=0)dialog.PrimaryButtonText(items.GetObjectAt(index).GetNamedString(L"status")==L"prepared"?L"Resume setup":L"Use this vault");});
    if(has_more){picker.more.Content(box_value(L"Load more vaults"));picker.more.Click([requested=picker.more_requested,weak_dialog](auto const&,auto const&){*requested=true;if(const auto dialog=weak_dialog.get())dialog.Hide();});content.Children().Append(picker.more);}
    picker.dialog.Content(content);return picker;
}
Windows::Foundation::IAsyncAction choose_cloud_storage(){
    const auto lifetime=get_strong();if(closing_ || cloud_vault_picker_open_ || cloud_busy_ || profile_job_busy_)co_return;
    cloud_vault_picker_open_=true;struct Reset{bool& flag;~Reset(){flag=false;}} reset{cloud_vault_picker_open_};
    try{
        const auto account_index=cloud_accounts_.SelectedIndex();if(account_index<0 || !cloud_account_rows_)co_return;
        const auto account=cloud_account_rows_.GetObjectAt(account_index).GetNamedString(L"account_identity");const auto client=cloud_client_id_;
        const auto same_account=[this,account,client]{const auto index=cloud_accounts_.SelectedIndex();return index>=0 && cloud_account_rows_ && static_cast<unsigned>(index)<cloud_account_rows_.Size() && cloud_account_rows_.GetObjectAt(index).GetNamedString(L"account_identity")==account && cloud_client_id_==client;};
        co_await run_cloud_action(L"list");if(closing_ || !cloud_last_action_ok_ || !same_account())co_return;
        for(;;){
            auto picker=make_cloud_vault_picker(cloud_vault_rows_,cloud_next_offset_>=0);const auto answer=co_await picker.dialog.ShowAsync();if(closing_)co_return;
            if(!same_account()){cloud_status_.Text(L"The selected account changed. Open Choose save storage again; no vault selection was made.");co_return;}
            if(*picker.more_requested){co_await run_cloud_action(L"more");if(closing_ || !cloud_last_action_ok_ || !same_account())co_return;continue;}
            if(answer==ContentDialogResult::Secondary){co_await run_cloud_action(L"create");if(closing_ || !cloud_last_action_ok_ || !same_account())co_return;
                if(cloud_vault_rows_.Size()==1 && cloud_vault_rows_.GetObjectAt(0).GetNamedString(L"status")==L"created"){cloud_vaults_.SelectedIndex(0);co_await run_cloud_action(L"select");co_return;}continue;}
            if(answer!=ContentDialogResult::Primary || picker.choices.SelectedIndex()<0)co_return;
            const auto selected=picker.rows.GetObjectAt(picker.choices.SelectedIndex());const auto folder=selected.GetNamedString(L"folder_id");int index=-1;
            for(unsigned i=0;i<cloud_vault_rows_.Size();++i)if(cloud_vault_rows_.GetObjectAt(i).GetNamedString(L"folder_id")==folder && cloud_vault_rows_.GetObjectAt(i).GetNamedString(L"status")==selected.GetNamedString(L"status")){index=static_cast<int>(i);break;}
            if(index<0){cloud_status_.Text(L"The vault list changed. Open Choose save storage again; no vault selection was made.");co_return;}
            cloud_vaults_.SelectedIndex(index);const bool resume=selected.GetNamedString(L"status")==L"prepared";co_await run_cloud_action(resume?L"resume":L"select");
            if(closing_ || !cloud_last_action_ok_ || !same_account())co_return;
            if(resume && cloud_vault_rows_.Size()==1 && cloud_vault_rows_.GetObjectAt(0).GetNamedString(L"folder_id")==folder && cloud_vault_rows_.GetObjectAt(0).GetNamedString(L"status")==L"created"){cloud_vaults_.SelectedIndex(0);co_await run_cloud_action(L"select");}
            co_return;
        }
    }catch(...){if(!closing_)show_error(L"Cloud storage setup unavailable",L"Could not finish selecting storage. Existing vaults, keys and saves were kept. Refresh Cloud before retrying.");}
}
fire_and_forget preview_cloud_vault_picker(){
    const auto lifetime=get_strong();if(!device_setup_probe || closing_ || error_dialog_visible_ || peer_dialog_open_)co_return;peer_dialog_open_=true;
    try{const auto rows=Windows::Data::Json::JsonArray::Parse(L"[{\"folder_id\":\"fixture-a\",\"name\":\"Desktop and handheld\",\"status\":\"available\"},{\"folder_id\":\"fixture-b\",\"name\":\"Unfinished synthetic setup\",\"status\":\"prepared\"}]");auto picker=make_cloud_vault_picker(rows,false);co_await picker.dialog.ShowAsync();peer_dialog_open_=false;}catch(...){peer_dialog_open_=false;}
}
