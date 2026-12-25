cmake_minimum_required(VERSION 3.21)
project(we-layerd-plasma-plugin VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_AUTOMOC ON)

include(GNUInstallDirs)

option(WE_PLASMA_BUILD_TESTS "Build Qt6 QML plugin integration tests" ON)

# Strictly public Qt6 modules only: no GuiPrivate, QuickPrivate, QmlPrivate, Plasma, or KF6.
# Requiring Qt 6.2+ lets the AppImage build on Ubuntu 22.04 produce a forward-compatible plugin
# that loads on every Plasma 6 host (Qt 6.6+).
find_package(Qt6 6.2 REQUIRED COMPONENTS Core Gui Quick Qml)
find_package(Threads REQUIRED)

add_library(we_plasma_plugin SHARED
    src/WePlasmaPlugin.hpp
    src/WePlasmaPlugin.cpp
    src/WePlasmaSurfaceItem.hpp
    src/WePlasmaSurfaceItem.cpp
)

target_include_directories(we_plasma_plugin
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/protocol
        ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_link_libraries(we_plasma_plugin
    PRIVATE
        Qt6::Core
        Qt6::Gui
        Qt6::Quick
        Qt6::Qml
        Threads::Threads
        ${CMAKE_DL_LIBS}
)

target_compile_definitions(we_plasma_plugin
    PRIVATE
        QT_NO_CAST_FROM_ASCII
        QT_NO_CAST_TO_ASCII
)

target_compile_options(we_plasma_plugin
    PRIVATE
        -Wall
        -Wextra
        -fvisibility=hidden
)

# Output qmldir next to the plugin binary in build/plugin/ for local testing and KPackage bundling.
set(WE_PLASMA_STAGED_PACKAGE_DIR "${CMAKE_CURRENT_BINARY_DIR}/staged/io.github.weLayerd.plasma")
set(WE_PLASMA_STAGED_PLUGIN_DIR "${WE_PLASMA_STAGED_PACKAGE_DIR}/contents/ui/plugin")

set_target_properties(we_plasma_plugin PROPERTIES
    LIBRARY_OUTPUT_DIRECTORY "${WE_PLASMA_STAGED_PLUGIN_DIR}"
)

add_custom_command(TARGET we_plasma_plugin POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E make_directory "${WE_PLASMA_STAGED_PACKAGE_DIR}"
    COMMAND ${CMAKE_COMMAND} -E copy_directory
        "${CMAKE_CURRENT_SOURCE_DIR}/package"
        "${WE_PLASMA_STAGED_PACKAGE_DIR}"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different
        "${CMAKE_CURRENT_SOURCE_DIR}/package/contents/ui/plugin/qmldir"
        "${WE_PLASMA_STAGED_PLUGIN_DIR}/qmldir"
    COMMENT "Staging Plasma 6 wallpaper KPackage with public-ABI QML plugin"
)

set(WE_PLASMA_INSTALL_DIR "${CMAKE_INSTALL_DATADIR}/plasma/wallpapers/io.github.weLayerd.plasma")
install(DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/package/"
    DESTINATION "${WE_PLASMA_INSTALL_DIR}"
    FILE_PERMISSIONS OWNER_READ OWNER_WRITE GROUP_READ WORLD_READ
    DIRECTORY_PERMISSIONS OWNER_READ OWNER_WRITE OWNER_EXECUTE GROUP_READ GROUP_EXECUTE WORLD_READ WORLD_EXECUTE
)
install(TARGETS we_plasma_plugin
    LIBRARY DESTINATION "${WE_PLASMA_INSTALL_DIR}/contents/ui/plugin"
    PERMISSIONS OWNER_READ OWNER_WRITE OWNER_EXECUTE GROUP_READ GROUP_EXECUTE WORLD_READ WORLD_EXECUTE
)

if(WE_PLASMA_BUILD_TESTS)
    enable_testing()

    add_executable(we_plasma_plugin_test
        tests/we_plasma_plugin_test.cpp
    )
    target_include_directories(we_plasma_plugin_test
        PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/protocol
    )
    target_link_libraries(we_plasma_plugin_test
        PRIVATE
            Qt6::Core
            Qt6::Gui
            Qt6::Quick
            Qt6::Qml
            Threads::Threads
    )
    add_dependencies(we_plasma_plugin_test we_plasma_plugin)

    add_test(
        NAME we_plasma_plugin_abi_check
        COMMAND ${CMAKE_CURRENT_SOURCE_DIR}/tests/check_public_abi.sh
            $<TARGET_FILE:we_plasma_plugin>
    )
    add_test(
        NAME we_plasma_plugin_integration
        COMMAND we_plasma_plugin_test "${WE_PLASMA_STAGED_PACKAGE_DIR}"
    )
    set_tests_properties(we_plasma_plugin_integration PROPERTIES
        ENVIRONMENT "QT_QPA_PLATFORM=offscreen"
    )
endif()
