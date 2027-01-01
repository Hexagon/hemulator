cmake_minimum_required(VERSION 3.21)
project(hemulator_tizen C CXX)

# The Samsung TV app. Build it with build.sh, which has the compiler ready.
if(NOT EMSCRIPTEN)
  message(FATAL_ERROR "This needs Samsung's Emscripten. See README.md.")
endif()
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_EXTENSIONS ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()
add_compile_options(-pthread)

add_subdirectory(../core core)
add_executable(hemulator src/main.cpp src/tv_screen.cpp)
target_compile_options(hemulator PRIVATE -Wall -Wextra)
target_link_libraries(hemulator PRIVATE hemu_client)
# Each request has a thread, and a stream has three
target_link_options(hemulator PRIVATE -O2 -pthread
  "SHELL:-s ENVIRONMENT_MAY_BE_TIZEN=1"
  "SHELL:-s USE_PTHREADS=1"
  "SHELL:-s PTHREAD_POOL_SIZE=8"
  "SHELL:-s TOTAL_MEMORY=134217728"
  "SHELL:-s NO_EXIT_RUNTIME=1"
  "SHELL:-s EXTRA_EXPORTED_RUNTIME_METHODS=['ccall']")
