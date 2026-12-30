cmake_minimum_required(VERSION 3.22)
project(hupb_sine_instrument C)
add_library(hupb_sine_instrument SHARED plugin.c)
target_include_directories(hupb_sine_instrument PRIVATE ../../include)
target_compile_features(hupb_sine_instrument PRIVATE c_std_11)
target_compile_options(hupb_sine_instrument PRIVATE -Wall -Wextra -Werror -fvisibility=hidden)
target_link_libraries(hupb_sine_instrument PRIVATE m)
set_target_properties(hupb_sine_instrument PROPERTIES
    OUTPUT_NAME "hupb_sine_instrument"
    C_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN YES)
