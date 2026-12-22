# ggml builds its Vulkan shader generator as a project inside the project, so
# deep that MSBuild runs over Windows' 260 characters and reports "No
# CMAKE_C_COMPILER could be found". This puts that one at the drive's root.
# Used through CMAKE_PROJECT_INCLUDE (release.yml, Windows).
set_property(DIRECTORY PROPERTY EP_PREFIX "$ENV{TARN_VK}")
