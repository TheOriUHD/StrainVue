# Native StrainVue compute backends. Each builds only if its toolchain is found.
#   cmake -S backends -B build/backends -DCMAKE_BUILD_TYPE=Release
#   cmake --build build/backends
# Copy the resulting libsv_backend_*.{so,dylib,dll} next to `sv` (or into a
# `backends/` folder there), or point STRAINVUE_BACKEND_PATH at the build dir.
cmake_minimum_required(VERSION 3.24)
project(strainvue_backends LANGUAGES C CXX)

set(SV_INCLUDE ${CMAKE_CURRENT_SOURCE_DIR}/include)

add_library(sv_backend_reference SHARED reference/sv_backend_reference.c)
target_include_directories(sv_backend_reference PRIVATE ${SV_INCLUDE})
set_target_properties(sv_backend_reference PROPERTIES C_VISIBILITY_PRESET hidden PREFIX "lib")

include(CheckLanguage)
check_language(CUDA)
if(CMAKE_CUDA_COMPILER)
  enable_language(CUDA)
  # RTX 50 series (Blackwell, sm_120) needs CUDA 12.8+; also keep PTX for future GPUs.
  if(NOT DEFINED CMAKE_CUDA_ARCHITECTURES)
    set(CMAKE_CUDA_ARCHITECTURES "75;80;86;89;90;120")
  endif()
  add_library(sv_backend_cuda SHARED gpu/sv_backend_gpu.cu)
  target_include_directories(sv_backend_cuda PRIVATE ${SV_INCLUDE})
  set_target_properties(sv_backend_cuda PROPERTIES CUDA_VISIBILITY_PRESET hidden PREFIX "lib")
  message(STATUS "StrainVue: building CUDA backend")
else()
  message(STATUS "StrainVue: CUDA not found, skipping CUDA backend")
endif()

check_language(HIP)
if(CMAKE_HIP_COMPILER)
  enable_language(HIP)
  add_library(sv_backend_hip SHARED gpu/sv_backend_gpu.cu)
  set_source_files_properties(gpu/sv_backend_gpu.cu TARGET_DIRECTORY sv_backend_hip PROPERTIES LANGUAGE HIP)
  target_compile_definitions(sv_backend_hip PRIVATE SV_HIP)
  target_include_directories(sv_backend_hip PRIVATE ${SV_INCLUDE})
  set_target_properties(sv_backend_hip PROPERTIES PREFIX "lib")
  message(STATUS "StrainVue: building HIP backend")
else()
  message(STATUS "StrainVue: HIP not found, skipping HIP backend")
endif()
