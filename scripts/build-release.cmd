@echo off
rem This machine's shell PATH is too long for cmd.exe during the wxWidgets
rem CMake test compile. Build inside vcvars64 with a trimmed PATH.
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "PATH=C:\Windows\system32;C:\Windows;C:\Program Files\CMake\bin;C:\Users\admin\AppData\Local\Programs\Python\Python314\Scripts;C:\Strawberry\perl\bin;C:\Program Files\LLVM\bin;C:\Users\admin\.cargo\bin"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
cargo build --release --manifest-path "%~dp0..\Cargo.toml" %*
