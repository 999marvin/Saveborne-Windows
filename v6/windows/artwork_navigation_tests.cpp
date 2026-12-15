#include "artwork_navigation.h"
#include <iostream>

int main(int argc,char** argv){
    if(argc!=2)return 2;
    saveborne::ArtworkNavigation navigation;
    const std::string html="<p>Saveborne</p>";
    const std::wstring uri=L"data:text/html;base64,PHA+U2F2ZWJvcm5lPC9wPg==";
    const auto require=[](bool value){if(!value)throw std::runtime_error("Artwork navigation regression");};
    try{
        if(std::string_view(argv[1])=="host-page"){
            navigation.prepare(html);require(navigation.accept(uri,false,false));
            require(!navigation.accept(uri,false,false)); // Permit is consumed.
            navigation.prepare(html);require(navigation.accept(L"about:blank",false,false));
            navigation.prepare(html);require(navigation.accept(L"data:text/html;charset=utf-8;base64,PHA+U2F2ZWJvcm5lPC9wPg==",false,false));
        }else if(std::string_view(argv[1])=="foreign-page"){
            navigation.prepare(html);
            for(const auto candidate:{L"https://www.steamgriddb.com/",L"file:///C:/config.json",L"data:text/html;base64,PHNjcmlwdD4=",L"data:text/html;base64,PHA+U2F2ZWJvcm5lPC9wPg==#fragment"})require(!navigation.accept(candidate,false,false));
            require(!navigation.accept(uri,true,false));require(!navigation.accept(uri,false,true));
            require(navigation.accept(uri,false,false));
            navigation.prepare(html);navigation.clear();require(!navigation.accept(uri,false,false));
        }else if(std::string_view(argv[1])=="selection-state"){
            const auto wide=saveborne::artwork_placement(1920,600,384,216,0.5,0);
            require(wide.width>691.19 && wide.width<691.21 && wide.height==216 && wide.left<-153.59 && wide.left>-153.61 && wide.top==0);
            const auto tall=saveborne::artwork_placement(600,900,384,216,0,1);
            require(tall.width==384 && tall.height==576 && tall.top==-360 && tall.left==0);
            const auto exact=saveborne::artwork_placement(1280,720,384,216,1,1);
            require(exact.width==384 && exact.height==216 && exact.left==0 && exact.top==0);
            using saveborne::ArtworkUpdate;using saveborne::artwork_update;
            require(artwork_update(L"choose_game",L"")==ArtworkUpdate::keep);
            require(artwork_update(L"key_required",L"")==ArtworkUpdate::keep);
            require(artwork_update(L"cached",L"")==ArtworkUpdate::keep);
            require(artwork_update(L"cached",L"C:/fixture/hero.png")==ArtworkUpdate::replace);
            require(artwork_update(L"reset",L"")==ArtworkUpdate::reset);
        }else return 2;
        std::cout<<"Artwork navigation check passed.\n";return 0;
    }catch(std::exception const& error){std::cerr<<error.what()<<'\n';return 1;}
}
