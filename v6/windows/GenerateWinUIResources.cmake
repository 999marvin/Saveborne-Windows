if(NOT EXISTS "${CONTROLS_PRI}" OR NOT EXISTS "${MAKEPRI}")
    message(FATAL_ERROR "The comparison requires the x64 WinUI theme resource index and MakePri.")
endif()

file(MAKE_DIRECTORY "${STAGING}")
file(COPY_FILE "${CONTROLS_PRI}" "${STAGING}/Microsoft.UI.Xaml.Controls.pri" ONLY_IF_DIFFERENT)
set(config "${STAGING}/priconfig.xml")
file(WRITE "${config}" [=[
<?xml version="1.0" encoding="UTF-8"?>
<resources targetOsVersion="10.0.0" majorVersion="1">
  <index root="\" startIndexAt="\">
    <default><qualifier name="Language" value="en-US"/></default>
    <indexer-config type="folder" foldernameAsQualifier="true" filenameAsQualifier="true" qualifierDelimiter="."/>
    <indexer-config type="PRI"/>
  </index>
</resources>
]=])
execute_process(
    COMMAND "${MAKEPRI}" new /pr "${STAGING}" /cf "${config}" /of "${OUTPUT}"
            /in SaveborneWinUI /o
    OUTPUT_QUIET
    ERROR_VARIABLE error_output
    RESULT_VARIABLE status)
if(NOT status EQUAL 0)
    message(FATAL_ERROR "MakePri could not build the WinUI theme index. ${error_output}")
endif()
file(SIZE "${OUTPUT}" output_size)
if(output_size LESS 1024)
    message(FATAL_ERROR "MakePri emitted an empty WinUI theme index.")
endif()
