cmake_minimum_required(VERSION 3.19)
project(dunit_cpp20_bootstrap LANGUAGES C CXX)

if(NOT CMAKE_CROSSCOMPILING OR NOT CMAKE_CXX_COMPILER_ID STREQUAL "Clang")
  message(FATAL_ERROR "Configure with the generated Dunit C++20 CMake toolchain")
endif()
add_library(project_math STATIC bridge.c arithmetic.cpp)
add_executable(cpp20_sdk main.cpp)
target_link_libraries(cpp20_sdk PRIVATE project_math)
