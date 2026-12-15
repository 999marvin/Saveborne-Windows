// Native shell and private Rust API worker; the WebView receives public asset
// metadata only. No API key, save path or privileged operation enters JavaScript.
void place_artwork(){
    if(closing_ || !library_artwork_ || !library_artwork_.Source())return;const auto bitmap=library_artwork_.Source().try_as<Media::Imaging::BitmapSource>();if(!bitmap || bitmap.PixelWidth()<=0 || bitmap.PixelHeight()<=0)return;
    position_artwork(library_artwork_,bitmap,art_view_w_,art_view_h_,art_crop_x_,art_crop_y_);
}
static void position_artwork(Image const& image,Media::Imaging::BitmapSource const& bitmap,double w,double h,double x,double y){
    const auto rect=saveborne::artwork_placement(bitmap.PixelWidth(),bitmap.PixelHeight(),w,h,x,y);
    image.Width(rect.width);image.Height(rect.height);image.Stretch(Media::Stretch::Uniform);
    Media::TranslateTransform offset;offset.X(rect.left);offset.Y(rect.top);image.RenderTransform(offset);
}
Windows::Data::Json::JsonObject artwork_request(std::wstring const& action,LibraryGame const& game) {
    using namespace Windows::Data::Json;JsonObject target;target.Insert(L"id",JsonValue::CreateStringValue(game.id));target.Insert(L"name",JsonValue::CreateStringValue(game.name));target.Insert(L"title_id",JsonValue::CreateStringValue(game.title_id));target.Insert(L"platform",JsonValue::CreateStringValue(game.platform));JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(action));request.Insert(L"target",target);return request;
}
static std::wstring artwork_error(std::uint32_t code) {
    if(code==100)return L"Configure a valid SteamGridDB API key under Settings → SteamGridDB artwork.";
    if(code==101)return L"SteamGridDB could not be reached. Check the connection and try again.";
    if(code==103)return L"No matching artwork was found. Try another artwork type or choose a local image.";
    if(code==106)return L"Settings changed during the request. Your existing artwork was kept; try again.";
    return L"Artwork could not be loaded or saved safely. Existing artwork and saves were kept.";
}
void apply_artwork_result(std::wstring const& id,Windows::Data::Json::JsonObject const& value) {
    if(closing_)return;
    const std::wstring path(value.GetNamedString(L"path",L""));const auto status=value.GetNamedString(L"status",L"");
    // Late automatic lookup/search results are not permission to clear artwork.
    if(saveborne::artwork_update(std::wstring_view(status),path)==saveborne::ArtworkUpdate::keep)return;
    for(auto& row:library_data_)if(row.id==id){
        const auto x=value.GetNamedNumber(L"crop_x",0.5),y=value.GetNamedNumber(L"crop_y",0.5);
        if(target_busy_ && (row.artwork!=path || row.crop_x!=x || row.crop_y!=y))inventory_refresh_pending_=true;
        row.artwork=path;row.crop_x=x;row.crop_y=y;
    }
    if(library_list_.SelectedItem()){const auto i=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(i<library_data_.size())load_game_artwork(library_data_[i]);}
}
void resume_selected_artwork(){
    if(closing_ || quit_requested_ || artwork_fetch_busy_ || !library_list_)return;
    if(const auto item=library_list_.SelectedItem()){const auto index=unbox_value<std::uint32_t>(item);if(index<library_data_.size()){const auto& game=library_data_[index];const auto failed=unavailable_artwork_attempted_.find(game.id);if(game.artwork.empty() || (failed!=unavailable_artwork_attempted_.end() && failed->second==game.artwork))resolve_artwork(game);}}
}
fire_and_forget resolve_artwork(LibraryGame game) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || !profile_mode_ || artwork_fetch_busy_ || artwork_attempted_.contains(game.id))co_return;
    artwork_attempted_.insert(game.id);artwork_fetch_busy_=true;const apartment_context ui;
    try {
        const auto directory=profile_directory();const auto request=to_string(artwork_request(L"resolve",game).Stringify());
        #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
        const auto fixture=artwork_lookup_probe?std::optional<saveborne::ProfileJobResult>(artwork_probe_response(game)):std::nullopt;
        #endif
        co_await resume_background();
        #if defined(SAVEBORNE_ENABLE_UI_PROBES) && SAVEBORNE_ENABLE_UI_PROBES == 1
        if(fixture)std::this_thread::sleep_for(std::chrono::milliseconds(200));const auto result=fixture?*fixture:saveborne::profile_media(directory,request);
        #else
        const auto result=saveborne::profile_media(directory,request);
        #endif
        co_await ui;
        if(!closing_){if(result.code==0){const auto current=std::find_if(library_data_.begin(),library_data_.end(),[&](auto const& row){return row.id==game.id;});if(current!=library_data_.end() && current->artwork==game.artwork && current->crop_x==game.crop_x && current->crop_y==game.crop_y)apply_artwork_result(game.id,Windows::Data::Json::JsonObject::Parse(result.json));}else record_event(L"Automatic artwork unavailable: "+std::to_wstring(result.code));}
    }catch(...){if(!closing_)record_event(L"Automatic artwork request interrupted.");}
    // Keep ownership through result application. Selection changes and a newly
    // configured key must resume even after an empty result or failed lookup.
    artwork_fetch_busy_=false;resume_selected_artwork();
}
struct ArtworkImportView {
    ContentDialog dialog{nullptr};TextBlock status{nullptr};ProgressRing progress{nullptr};
    std::shared_ptr<void> cancel;bool running=true;
};
fire_and_forget run_artwork_import(std::shared_ptr<ArtworkImportView> view,std::shared_ptr<SensitiveDeviceRequest> request){
    const auto lifetime=get_strong();
    try {
        const auto directory=profile_directory();const apartment_context ui;
        co_await resume_background();const auto result=saveborne::copy_artwork_from_device_code(directory,request->value,view->cancel.get());request.reset();co_await ui;
        view->running=false;if(device_enrollment_cancel_==view->cancel)device_enrollment_cancel_.reset();finish_profile_job();if(closing_)co_return;
        view->progress.IsActive(false);view->progress.Visibility(Visibility::Collapsed);view->dialog.CloseButtonText(L"Close");
        if(result.code){view->dialog.Title(box_value(L"Artwork settings not copied"));view->status.Text(device_code_error(result.code));co_return;}
        view->dialog.Title(box_value(L"Artwork settings copied"));view->status.Text(L"Your artwork key was copied. New artwork downloads will use it. Google sign-in, saves and your other settings were kept.");record_event(L"Artwork settings copied from a paired device. Google account credentials and saves were not transferred.");
        artwork_attempted_.clear();if(library_list_.SelectedItem()){const auto i=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(i<library_data_.size())load_game_artwork(library_data_[i]);}
    }catch(...){view->running=false;if(device_enrollment_cancel_==view->cancel)device_enrollment_cancel_.reset();finish_profile_job();if(!closing_){view->progress.IsActive(false);view->progress.Visibility(Visibility::Collapsed);view->dialog.CloseButtonText(L"Close");view->status.Text(L"The artwork copy could not finish. Check artwork settings before retrying. Saves and Google sign-in were kept.");}}
}
fire_and_forget copy_artwork_from_device(){
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode || profile_job_busy_ || workspace_state_!=WorkspaceState::Ready)co_return;
    bool owned=false;const auto finish=[this,&owned]{if(owned){owned=false;finish_profile_job();}};
    try {
        TextBox code;code.PlaceholderText(L"000 000");code.MaxLength(7);code.FontSize(28);code.TextAlignment(TextAlignment::Center);Automation::AutomationProperties::SetName(code,L"Artwork connection code");
        StackPanel form;form.Spacing(14);form.Children().Append(label(L"On your other device, open Pairing, select Include artwork settings, then Connect another device. Enter its code here. Keep both devices on the same local network.",14));form.Children().Append(code);form.Children().Append(label(L"Copies only the SteamGridDB API key into this device's protected settings. Both devices must already use the same vault key. An existing artwork key will be replaced.",13));
        ContentDialog entry;entry.XamlRoot(window_.Content().XamlRoot());entry.Title(box_value(L"Copy artwork from device"));entry.Content(form);entry.PrimaryButtonText(L"Copy artwork settings");entry.CloseButtonText(L"Cancel");entry.IsPrimaryButtonEnabled(false);const weak_ref<ContentDialog> weak_entry{entry};code.TextChanged([weak_entry](IInspectable const& sender,auto const&){if(const auto dialog=weak_entry.get())dialog.IsPrimaryButtonEnabled(valid_short_device_code(sender.as<TextBox>().Text()));});
        auto request=std::make_shared<SensitiveDeviceRequest>();entry.PrimaryButtonClick([code,request](auto const&,auto const&){using namespace Windows::Data::Json;JsonObject model;model.Insert(L"code",JsonValue::CreateStringValue(code.Text()));model.Insert(L"device",JsonValue::CreateStringValue(enrollment_device_name()));model.Insert(L"consent",JsonValue::CreateBooleanValue(true));model.Insert(L"artwork_only",JsonValue::CreateBooleanValue(true));request->value=to_string(model.Stringify());code.Text(L"");model.Remove(L"code");});
        const auto answer=co_await entry.ShowAsync();code.Text(L"");if(closing_ || quit_requested_ || answer!=ContentDialogResult::Primary || request->value.empty())co_return;
        if(isolated_fixture){show_error(L"Synthetic artwork copy",L"Connection submission is disabled in this fixture. No key was copied and no network request was made.");co_return;}
        if(profile_job_busy_){show_error(L"Artwork copy unavailable",L"Another settings operation is finishing. Try again shortly.");co_return;}
        profile_job_busy_=true;owned=true;const apartment_context ui;co_await resume_background();const auto addresses=saveborne::device_enrollment_addresses();co_await ui;
        if(closing_ || quit_requested_){finish();co_return;}
        if(addresses.empty()){finish();show_error(L"Artwork copy unavailable",L"Connect both devices to the same local network, then try again.");co_return;}
        using namespace Windows::Data::Json;auto model=JsonObject::Parse(to_hstring(request->value));JsonArray interfaces;for(const auto& ip:addresses)interfaces.Append(JsonValue::CreateStringValue(ip));model.Insert(L"interfaces",interfaces);request->value=to_string(model.Stringify());model.Remove(L"code");
        auto view=std::make_shared<ArtworkImportView>();view->cancel=std::shared_ptr<void>(saveborne_cloud_cancel_create(),saveborne_cloud_cancel_destroy);if(!view->cancel)throw_hresult(E_OUTOFMEMORY);
        view->dialog=ContentDialog();view->dialog.XamlRoot(window_.Content().XamlRoot());view->dialog.Title(box_value(L"Copying artwork settings"));view->dialog.CloseButtonText(L"Cancel");StackPanel progress;progress.Spacing(14);view->status=label(L"Finding and authenticating your other device...",14);view->progress=ProgressRing();view->progress.Width(24);view->progress.Height(24);view->progress.IsActive(true);progress.Children().Append(view->status);progress.Children().Append(view->progress);view->dialog.Content(progress);
        const auto shown=view->dialog.ShowAsync();device_enrollment_cancel_=view->cancel;owned=false;run_artwork_import(view,std::move(request));co_await shown;if(view->running)saveborne_cloud_cancel_request(view->cancel.get());
    }catch(...){finish();if(!closing_)show_error(L"Artwork copy unavailable",L"Could not start the artwork copy. Your existing settings were kept.");}
}
fire_and_forget configure_artwork() {
    const auto lifetime=get_strong();if(closing_ || demo_mode || profile_job_busy_)co_return;
    bool owned=false;const auto finish=[this,&owned]{if(owned){owned=false;finish_profile_job();}};
    try {
        PasswordBox key;key.Header(box_value(L"SteamGridDB API key"));key.MaxLength(256);StackPanel form;form.Spacing(12);form.Children().Append(label(L"Enter your API key to enable automatic artwork and the image picker. It stays in the protected Saveborne profile. An empty value disables new artwork downloads; cached images remain available.",14));form.Children().Append(key);
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"SteamGridDB artwork"));dialog.Content(form);dialog.PrimaryButtonText(L"Save");dialog.SecondaryButtonText(L"Copy from device...");dialog.CloseButtonText(L"Cancel");
        const auto submission=std::make_shared<std::unique_ptr<SensitivePeerRequest>>();dialog.PrimaryButtonClick([key,submission](auto const&,auto const&){using namespace Windows::Data::Json;JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"set_key"));request.Insert(L"api_key",JsonValue::CreateStringValue(key.Password()));*submission=std::make_unique<SensitivePeerRequest>();(*submission)->value=to_string(request.Stringify());key.Password(L"");request.Remove(L"api_key");});
        const auto answer=co_await dialog.ShowAsync();key.Password(L"");if(closing_)co_return;if(answer==ContentDialogResult::Secondary){copy_artwork_from_device();co_return;}if(answer!=ContentDialogResult::Primary || !*submission)co_return;
        if(profile_job_busy_){show_error(L"Artwork settings not saved",L"Another Saveborne operation is finishing. Retry saving the artwork settings when it completes.");co_return;}profile_job_busy_=true;owned=true;const auto directory=profile_directory();const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_media(directory,(*submission)->value);submission->reset();co_await ui;finish();if(closing_)co_return;
        if(result.code){show_error(L"Artwork settings not saved",artwork_error(result.code));co_return;}artwork_attempted_.clear();if(library_list_.SelectedItem()){const auto i=unbox_value<std::uint32_t>(library_list_.SelectedItem());if(i<library_data_.size())load_game_artwork(library_data_[i]);}
    }catch(...){finish();if(!closing_)show_error(L"Artwork settings",L"Could not save artwork settings. Existing settings were retained.");}
}
static std::wstring artwork_html(std::wstring data) {
    for(std::size_t p=0;(p=data.find(L'<',p))!=std::wstring::npos;p+=6)data.replace(p,1,L"\\u003c");
    return LR"HTML(<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src https://cdn2.steamgriddb.com https://cdn.steamgriddb.com; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<style>
*{box-sizing:border-box}body{margin:0;background:#262626;color:#f5f5f5;font:14px 'Segoe UI',sans-serif}button{font:inherit;color:inherit;cursor:pointer;background:#333;border:1px solid #484848;border-radius:7px}button:hover{background:#3d3d3d}button:focus-visible,input:focus-visible{outline:2px solid #60cdff;outline-offset:2px}nav{display:flex;gap:4px;padding:4px;background:#202020;border-radius:8px;margin-bottom:12px}nav button{padding:7px 12px;border:0;background:transparent}nav button[aria-pressed=true]{background:#3b3b3b;border-bottom:2px solid #60cdff}#games{display:grid;gap:6px;margin-bottom:12px}#games button{text-align:left;padding:10px 12px}main{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;padding:3px}main button{padding:0;overflow:hidden;text-align:left;border:2px solid transparent}main button.chosen{border-color:#60cdff}img{display:block;width:100%;aspect-ratio:16/9;object-fit:cover;background:#181818}main span{display:block;padding:9px 10px;color:#ccc}.chosen span{color:#60cdff}#status{color:#ccc;margin:12px 3px;line-height:1.5}#crop{padding:12px;margin:12px 3px;background:#303030;border-radius:8px}#crop label{display:flex;align-items:center;gap:12px;margin:7px 0}#crop input{flex:1;accent-color:#60cdff}footer{margin:12px 3px}footer button{padding:7px 12px}#empty{display:none}button:disabled{opacity:.5;cursor:default}
</style><nav id="tabs" aria-label="Artwork type"></nav><div id="games"></div><main id="images"></main><p id="status" role="status"></p><section id="crop" hidden><strong>Crop position</strong><label>Horizontal<input id="cropx" aria-label="Horizontal crop position" type="range" min="0" max="100" value="50"></label><label>Vertical<input id="cropy" aria-label="Vertical crop position" type="range" min="0" max="100" value="50"></label></section><footer><button id="reset">Use automatic artwork</button></footer><script>
const data=)HTML"+data+LR"HTML(;
const $=s=>document.querySelector(s),x=$('#cropx'),y=$('#cropy');x.value=100*(data.crop_x??.5);y.value=100*(data.crop_y??.5);let chosen=null,selectedImage=null;
const send=m=>chrome.webview.postMessage(JSON.stringify({...m,crop_x:x.value/100,crop_y:y.value/100}));
function position(){if(selectedImage)selectedImage.style.objectPosition=x.value+'% '+y.value+'%';if(chosen)send(chosen)}x.oninput=position;y.oninput=position;
for(const kind of ['heroes','grids','logos','icons']){const b=document.createElement('button');b.textContent=kind[0].toUpperCase()+kind.slice(1);b.setAttribute('aria-pressed',String(kind===(data.kind||'heroes')));b.onclick=()=>send({action:'browse',kind,game_id:data.game_id||0});$('#tabs').append(b)}
for(const game of data.games||[]){const b=document.createElement('button');b.textContent=game.name;b.onclick=()=>send({action:'browse',kind:'heroes',game_id:game.id});$('#games').append(b)}
for(const asset of data.assets||[]){const b=document.createElement('button'),img=document.createElement('img'),caption=document.createElement('span');img.src=asset.thumb||asset.url;img.alt='Artwork option';img.loading='lazy';caption.textContent='Select artwork';b.append(img,caption);b.onclick=()=>{document.querySelectorAll('.chosen').forEach(e=>{e.classList.remove('chosen');e.querySelector('span').textContent='Select artwork'});b.classList.add('chosen');img.src=asset.url;caption.textContent='✓ Selected';selectedImage=img;chosen={action:'select',kind:asset.kind,game_id:asset.game_id,asset_id:asset.id};$('#crop').hidden=false;position();$('#status').textContent='Choose Apply artwork to save your selection.'};$('#images').append(b)}
$('#status').textContent=data.message||((data.assets||[]).length?'Select an image below. Crop controls appear after selection.':data.status==='choose_game'?((data.games||[]).length?'Choose the matching game above.':'No matching games. Try another name in the search bar.'):'No artwork in this category. Try another type or search for a game.');
$('#reset').onclick=()=>{chosen=null;selectedImage=null;$('#crop').hidden=true;x.value=y.value=50;
document.querySelectorAll('.chosen').forEach(e=>{e.classList.remove('chosen');e.querySelector('span').textContent='Select artwork'});
$('#status').textContent='Automatic artwork selected. Choose Apply artwork to confirm.';send({action:'reset'})};
</script>)HTML";
}
static void navigate_artwork(WebView2 const& web,std::wstring const& html) {
    web.Tag(box_value(html));web.NavigateToString(html);
}
static std::wstring artwork_state_html(std::wstring const& message) {
    using namespace Windows::Data::Json;
    JsonObject state;state.Insert(L"message",JsonValue::CreateStringValue(message));
    return artwork_html(std::wstring(state.Stringify()));
}
fire_and_forget browse_artwork(LibraryGame game,WebView2 web,TextBlock status,Windows::Data::Json::JsonObject message,std::shared_ptr<std::uint64_t> generation) {
    const auto lifetime=get_strong();if(closing_)co_return;const auto ticket=++*generation;
    try {using namespace Windows::Data::Json;const bool search=message.GetNamedString(L"action",L"")==L"search";auto request=artwork_request(search?L"search":L"browse",game);if(search){request.Insert(L"query",message.GetNamedValue(L"query"));}else{const auto kind=message.GetNamedString(L"kind",L"heroes");if(kind!=L"heroes" && kind!=L"grids" && kind!=L"logos" && kind!=L"icons")co_return;request.Insert(L"kind",JsonValue::CreateStringValue(kind));const auto id=message.GetNamedNumber(L"game_id",0);if(id>0 && id<=UINT32_MAX && std::floor(id)==id)request.Insert(L"game_id",JsonValue::CreateNumberValue(id));}
        status.Text(L"Loading SteamGridDB artwork…");navigate_artwork(web,artwork_state_html(L"Loading SteamGridDB artwork…"));const auto bytes=to_string(request.Stringify());const auto directory=profile_directory();const apartment_context ui;co_await resume_background();const auto result=saveborne::profile_media(directory,bytes);co_await ui;if(closing_ || ticket!=*generation)co_return;
        if(result.code){const auto error=artwork_error(result.code);status.Text(error);navigate_artwork(web,artwork_state_html(error));co_return;}auto page=JsonObject::Parse(result.json);page.Insert(L"crop_x",JsonValue::CreateNumberValue(game.crop_x));page.Insert(L"crop_y",JsonValue::CreateNumberValue(game.crop_y));navigate_artwork(web,artwork_html(std::wstring(page.Stringify())));status.Text(L"Select artwork, adjust its position if needed, then choose Apply artwork.");
    }catch(...){if(!closing_ && ticket==*generation){const std::wstring error=L"Artwork browser could not load. Existing artwork was retained.";status.Text(error);try{navigate_artwork(web,artwork_state_html(error));}catch(...){}}}
}
fire_and_forget initialize_artwork_browser(LibraryGame game,WebView2 web,TextBlock status,ContentDialog dialog,std::shared_ptr<Windows::Data::Json::JsonObject> selection,std::shared_ptr<std::uint64_t> generation,std::shared_ptr<bool> open) {
    const auto lifetime=get_strong();if(closing_ || !*open)co_return;const auto startup=*generation;unsigned stage=1;
    try {
        const auto directory=std::filesystem::path(known_folder(FOLDERID_LocalAppData))/L"Saveborne"/L"WebView2"/L"Artwork";
        std::filesystem::create_directories(directory);{saveborne::PinnedLocalDirectory check;if(!check.open(directory))throw_hresult(E_ACCESSDENIED);}
        stage=2;const auto environment=co_await Microsoft::Web::WebView2::Core::CoreWebView2Environment::CreateWithOptionsAsync(L"",directory.wstring(),nullptr);
        if(closing_ || !*open || startup!=*generation)co_return;stage=3;co_await web.EnsureCoreWebView2Async(environment);if(closing_ || !*open || startup!=*generation)co_return;stage=4;
        const auto core=web.CoreWebView2();core.Settings().AreDevToolsEnabled(false);core.Settings().AreDefaultContextMenusEnabled(false);
        const auto weak=get_weak();
        core.NavigationStarting([weak,web,open](auto const&,auto const& args){args.Cancel(true);const auto app=weak.get();if(!app || app->closing_ || !*open)return;try{saveborne::ArtworkNavigation navigation;const auto pending=web.Tag();if(pending)navigation.prepare(to_string(unbox_value<hstring>(pending)));const bool accepted=navigation.accept(std::wstring_view(args.Uri()),args.IsRedirected(),args.IsUserInitiated());if(accepted){web.Tag(nullptr);args.Cancel(false);}}catch(...){}});
        core.NavigationCompleted([weak,status,open](auto const&,auto const& args){const auto app=weak.get();if(!app || app->closing_ || !*open)return;if(!args.IsSuccess() && args.WebErrorStatus()!=Microsoft::Web::WebView2::Core::CoreWebView2WebErrorStatus::OperationCanceled)status.Text(L"Artwork page failed to render ("+std::to_wstring(static_cast<int>(args.WebErrorStatus()))+L"). Local images remain available.");});core.NewWindowRequested([](auto const&,auto const& args){args.Handled(true);});
        core.WebMessageReceived([weak,game,web,status,dialog,selection,generation,open](auto const&,auto const& args){const auto app=weak.get();if(!app || app->closing_ || !*open)return;try{if(args.Source()!=L"about:blank")return;const auto text=args.TryGetWebMessageAsString();if(text.size()>4096)return;const auto message=Windows::Data::Json::JsonObject::Parse(text);const auto action=message.GetNamedString(L"action");if(action==L"browse"){dialog.IsPrimaryButtonEnabled(false);app->browse_artwork(game,web,status,message,generation);}else if(action==L"select" || action==L"reset"){*selection=message;dialog.IsPrimaryButtonEnabled(true);status.Text(action==L"reset"?L"Default artwork selected. Choose Apply artwork to confirm.":L"Artwork selected. Choose Apply artwork to save.");}}catch(...){status.Text(L"Invalid artwork selection ignored.");}});
        browse_artwork(game,web,status,Windows::Data::Json::JsonObject(),generation);
    }catch(hresult_error const& error){if(!closing_ && *open && startup==*generation){wchar_t code[16]{};swprintf_s(code,L"0x%08X",static_cast<unsigned int>(error.code().value));const auto reason=L"WebView2 startup stage "+std::to_wstring(stage)+L": "+code;record_event(reason);status.Text(reason+L". Local images remain available.");}}
    catch(...){if(!closing_ && *open && startup==*generation){record_event(L"WebView2 startup failed before a runtime error code was available.");status.Text(L"WebView2 cache setup failed. Local images remain available.");}}
}
fire_and_forget apply_picker_artwork(ContentDialogButtonClickEventArgs args,ContentDialog dialog,LibraryGame game,std::shared_ptr<Windows::Data::Json::JsonObject> selection,std::shared_ptr<Windows::Data::Json::JsonObject> applied,TextBlock status,std::shared_ptr<bool> open) {
    const auto lifetime=get_strong();const auto deferral=args.GetDeferral();args.Cancel(true);
    if(closing_ || quit_requested_ || !*open){deferral.Complete();co_return;}
    if(artwork_edit_busy_){status.Text(L"Another artwork selection is being saved. Try again shortly.");deferral.Complete();co_return;}
    dialog.IsPrimaryButtonEnabled(false);bool owned=false;const auto finish=[this,&owned]{if(owned){owned=false;artwork_edit_busy_=false;}};
    try {using namespace Windows::Data::Json;
        const auto choice=JsonObject::Parse(selection->Stringify());const auto action=choice.GetNamedString(L"action");auto request=artwork_request(std::wstring(action),game);
        if(action==L"select"){for(const auto field:{L"kind",L"game_id",L"asset_id",L"crop_x",L"crop_y"})request.Insert(field,choice.GetNamedValue(field));}else if(action!=L"reset")throw_hresult(E_INVALIDARG);
        artwork_edit_busy_=true;owned=true;status.Text(L"Downloading and saving the selected artwork…");const auto directory=profile_directory();const auto bytes=to_string(request.Stringify());const apartment_context ui;
        co_await resume_background();const auto result=saveborne::profile_media(directory,bytes);co_await ui;finish();if(closing_ || !*open){deferral.Complete();co_return;}
        if(result.code){status.Text(artwork_error(result.code));dialog.IsPrimaryButtonEnabled(true);}
        else{auto value=JsonObject::Parse(result.json);if(action==L"select" && value.GetNamedString(L"path",L"").empty())throw_hresult(E_FAIL);*applied=value;args.Cancel(false);}
    }catch(...){finish();if(!closing_ && *open){status.Text(L"Artwork could not be applied. Your current displayed artwork was kept. Try another image or a local file.");dialog.IsPrimaryButtonEnabled(true);}}
    deferral.Complete();
}
fire_and_forget change_game_artwork(LibraryGame game) {
    const auto lifetime=get_strong();if(closing_ || quit_requested_ || demo_mode)co_return;
    using namespace Windows::Data::Json;
    const auto generation=std::make_shared<std::uint64_t>(0);const auto open=std::make_shared<bool>(true);WebView2 web{nullptr};
    try {web=WebView2();web.Width(650);web.Height(440);const auto status=label(L"Opening artwork browser…",13);StackPanel form;form.Spacing(12);form.Children().Append(label(game.name.c_str(),18));AutoSuggestBox search;search.PlaceholderText(L"Search SteamGridDB games");search.QueryIcon(SymbolIcon(Symbol::Find));search.MaxWidth(650);form.Children().Append(search);form.Children().Append(web);form.Children().Append(status);
        ContentDialog dialog;dialog.XamlRoot(window_.Content().XamlRoot());dialog.Title(box_value(L"Change artwork"));dialog.Content(form);dialog.PrimaryButtonText(L"Apply artwork");dialog.IsPrimaryButtonEnabled(false);dialog.SecondaryButtonText(L"Local image…");dialog.CloseButtonText(L"Cancel");
        const auto selection=std::make_shared<JsonObject>();const auto accepted=std::make_shared<JsonObject>();
        dialog.Resources().Insert(box_value(L"ContentDialogMaxWidth"),box_value(760.0));
        search.QuerySubmitted([this,game,web,status,dialog,selection,generation,open](AutoSuggestBox const& sender,auto const&){if(closing_ || !*open || artwork_edit_busy_)return;const auto query=sender.Text();if(query.empty()){status.Text(L"Enter a game name to search SteamGridDB.");return;}*selection=JsonObject();dialog.IsPrimaryButtonEnabled(false);JsonObject request;request.Insert(L"action",JsonValue::CreateStringValue(L"search"));request.Insert(L"query",JsonValue::CreateStringValue(query));if(!web.CoreWebView2()){status.Text(L"The artwork browser is still starting. Try search again in a moment.");return;}browse_artwork(game,web,status,request,generation);});
        const auto initialized=std::make_shared<bool>(false);
        web.Loaded([this,game,web,status,dialog,selection,generation,initialized,open](auto const&,auto const&){if(closing_ || !*open || *initialized)return;*initialized=true;initialize_artwork_browser(game,web,status,dialog,selection,generation,open);});
        dialog.Opened([this,game,web,status,dialog,selection,generation,initialized,open](auto const&,auto const&){if(closing_ || !*open || *initialized || !web.IsLoaded())return;*initialized=true;initialize_artwork_browser(game,web,status,dialog,selection,generation,open);});
        dialog.PrimaryButtonClick([this,game,dialog,selection,accepted,status,open](auto const&,ContentDialogButtonClickEventArgs const& args){apply_picker_artwork(args,dialog,game,selection,accepted,status,open);});
        dialog.Closed([generation,open,web](auto const&,auto const&){*open=false;++*generation;try{web.Close();}catch(...){}});
        const auto answer=co_await dialog.ShowAsync();if(closing_)co_return;
        if(answer==ContentDialogResult::Secondary){change_local_game_artwork(game);co_return;}if(answer!=ContentDialogResult::Primary)co_return;
        artwork_attempted_.erase(game.id);apply_artwork_result(game.id,*accepted);
    }catch(...){*open=false;++*generation;try{if(web)web.Close();}catch(...){}if(!closing_)show_error(L"Artwork picker",L"The artwork picker could not complete. Existing artwork and saves were retained.");}
}
