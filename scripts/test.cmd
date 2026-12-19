@echo off
rem Same trimmed-PATH wrapper as build-release.cmd, for cargo test.
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "PATH=C:\Windows\system32;C:\Windows;C:\Program Files\CMake\bin;C:\Users\admin\AppData\Local\Programs\Python\Python314\Scripts;C:\Strawberry\perl\bin;C:\Program Files\LLVM\bin;C:\Users\admin\.cargo\bin"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
cargo test --manifest-path "%~dp0..\Cargo.toml" %*
