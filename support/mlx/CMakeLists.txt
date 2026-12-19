cmake_minimum_required(VERSION 3.20)
project(ct_mlx LANGUAGES CXX)

# Only the C interface used by the local Rust recognizer. Audio analysis is
# performed in Rust, so we do not build MLX's optional FFT or CUDA bindings.
find_package(MLX 0.31.2 EXACT CONFIG REQUIRED)
# The native SDK embeds absolute paths to its builder's Xcode. Let the
# selected local SDK resolve those same system frameworks on every builder.
set_property(TARGET mlx PROPERTY INTERFACE_LINK_LIBRARIES
             "-framework Metal" "-framework Foundation"
             "-framework QuartzCore" "-framework Accelerate")
add_library(ct_mlx SHARED)
target_compile_features(ct_mlx PRIVATE cxx_std_20)
target_include_directories(ct_mlx PRIVATE "${MLX_C_SOURCE}")
foreach(unit IN ITEMS array closure device distributed_group error fast io
                      io_types map memory metal ops stream string transforms
                      transforms_impl vector version)
    target_sources(ct_mlx PRIVATE "${MLX_C_SOURCE}/mlx/c/${unit}.cpp")
endforeach()
target_link_libraries(ct_mlx PRIVATE mlx)
set_target_properties(ct_mlx PROPERTIES PREFIX "" BUILD_WITH_INSTALL_RPATH TRUE
                                       INSTALL_RPATH "@loader_path")
