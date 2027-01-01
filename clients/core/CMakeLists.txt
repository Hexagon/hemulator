cmake_minimum_required(VERSION 3.21)
project(hemulator_client C CXX)

# The part of the thin clients that is the same on all devices. See README.md.

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()

include(FetchContent)
if(POLICY CMP0135)
  cmake_policy(SET CMP0135 NEW)
endif()

# TLS, certificates and ciphers
FetchContent_Declare(mbedtls
  URL https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-3.6.8/mbedtls-3.6.8.tar.bz2
  URL_HASH SHA256=bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b)
set(ENABLE_PROGRAMS OFF CACHE BOOL "" FORCE)
set(ENABLE_TESTING OFF CACHE BOOL "" FORCE)
set(MBEDTLS_FATAL_WARNINGS OFF CACHE BOOL "" FORCE)
if(EMSCRIPTEN)
  set(MBEDTLS_USER_CONFIG_FILE ${CMAKE_CURRENT_SOURCE_DIR}/emscripten_mbedtls_config.h CACHE FILEPATH "" FORCE)
endif()

# The control stream
FetchContent_Declare(enet
  URL https://github.com/lsalzman/enet/archive/refs/tags/v1.3.18.tar.gz
  URL_HASH SHA256=28603c895f9ed24a846478180ee72c7376b39b4bb1287b73877e5eae7d96b0dd
  # Without its own build file, which wants what a TV does not have
  SOURCE_SUBDIR none)

# The sound
FetchContent_Declare(opus
  URL https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz
  URL_HASH SHA256=6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1)
set(OPUS_BUILD_PROGRAMS OFF CACHE BOOL "" FORCE)
set(OPUS_BUILD_TESTING OFF CACHE BOOL "" FORCE)
if(EMSCRIPTEN)
  # It takes WebAssembly for an x86
  set(OPUS_DISABLE_INTRINSICS ON CACHE BOOL "" FORCE)
endif()

FetchContent_MakeAvailable(mbedtls enet opus)

add_library(enet_portable STATIC
  ${enet_SOURCE_DIR}/callbacks.c
  ${enet_SOURCE_DIR}/host.c
  ${enet_SOURCE_DIR}/list.c
  ${enet_SOURCE_DIR}/packet.c
  ${enet_SOURCE_DIR}/peer.c
  ${enet_SOURCE_DIR}/protocol.c)
target_include_directories(enet_portable PUBLIC ${enet_SOURCE_DIR}/include)

find_package(Threads REQUIRED)
add_library(hemu_client STATIC
  src/audio.cpp
  src/control.cpp
  src/crypto.cpp
  src/enet_sockets.cpp
  src/http.cpp
  src/input.cpp
  src/net.cpp
  src/recovery.cpp
  src/rtsp.cpp
  src/server.cpp
  src/stream.cpp
  src/video.cpp)
target_include_directories(hemu_client PUBLIC src)
target_compile_options(hemu_client PRIVATE -Wall -Wextra)
target_link_libraries(hemu_client PUBLIC Threads::Threads
  PRIVATE mbedtls mbedx509 mbedcrypto enet_portable opus)

option(HEMU_CLIENT_TESTS "Build the tests and the program for the terminal" ${PROJECT_IS_TOP_LEVEL})
if(HEMU_CLIENT_TESTS)
  enable_testing()
  add_executable(client_tests tests/tests.cpp)
  target_link_libraries(client_tests PRIVATE hemu_client)
  add_test(NAME client_tests COMMAND client_tests)
  add_executable(hemu-client tests/terminal.cpp)
  target_link_libraries(hemu-client PRIVATE hemu_client)
endif()
