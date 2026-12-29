cmake_minimum_required(VERSION 3.31)
project(dunit_cpp23_runtime LANGUAGES CXX)
add_executable(cpp23_runtime main.cpp)
set_target_properties(cpp23_runtime PROPERTIES CXX_STANDARD 23 CXX_STANDARD_REQUIRED YES CXX_EXTENSIONS NO)
