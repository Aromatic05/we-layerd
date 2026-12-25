{
  lib,
  stdenv,
  rustPlatform,
  rendererSrc,
  aws-lc,
  cmake,
  cudaSupport ? false,
  cudaPackages,
  pkg-config,
  makeWrapper,
  cef-binary,
  directx-shader-compiler,
  fontconfig,
  freetype,
  gst_all_1,
  gtk3,
  libayatana-appindicator,
  libdrm,
  libglvnd,
  libva,
  libxkbcommon,
  libpulseaudio,
  lz4,
  mesa,
  pango,
  qt6,
  vulkan-headers,
  vulkan-loader,
  wayland,
  wayland-scanner,
  wayland-protocols,
  xdotool,
}:
let
  manifest = lib.importTOML ../../Cargo.toml;
  waylandRuntimeLibraryPath = lib.makeLibraryPath [ wayland ];
  # iced's wgpu renderer dlopens libvulkan/libEGL at runtime; without them on
  # LD_LIBRARY_PATH it silently falls back to tiny-skia/softbuffer CPU rendering.
  guiRuntimeLibraryPath = lib.makeLibraryPath [
    libayatana-appindicator
    libglvnd
    vulkan-loader
    wayland
  ];

  renderer = stdenv.mkDerivation {
    pname = "wallpaper-engine-renderer";
    version = "0-unstable";
    src = rendererSrc;

    nativeBuildInputs = [
      cmake
      pkg-config
      wayland-scanner
    ];

    buildInputs = [
      cef-binary
      directx-shader-compiler
      fontconfig
      freetype
      gst_all_1.gstreamer
      gst_all_1.gst-plugins-base
      gst_all_1.gst-plugins-bad
      gtk3
      libdrm
      libglvnd
      libva
      libxkbcommon
      lz4
      mesa
      pango
      vulkan-headers
      vulkan-loader
      wayland
      wayland-protocols
    ]
    ++ lib.optionals cudaSupport [ cudaPackages.cuda_cudart ];

    cmakeFlags = [
      "-DBUILD_WEWEB=ON"
      "-DBUILD_QML=OFF"
      "-DBUILD_TESTING=OFF"
      "-DHANABI_BUILD_VENDORED_DXC=OFF"
      "-DCEF_ROOT=${cef-binary}"
      "-DCMAKE_INSTALL_LIBDIR=lib"
    ];
    # check for cuda header
    postConfigure = lib.optionalString cudaSupport ''
      grep -q "HANABI_HAS_CUDA_HEADER:INTERNAL=1" CMakeCache.txt
    '';
  };

  plasmaPlugin = stdenv.mkDerivation {
    pname = "we-layerd-plasma-plugin";
    version = manifest.package.version;
    src = ../../contrib/plasma-wallpaper-plugin;

    nativeBuildInputs = [
      cmake
      pkg-config
    ];

    buildInputs = [
      qt6.qtbase
      qt6.qtdeclarative
    ];

    cmakeFlags = [
      "-DCMAKE_BUILD_TYPE=Release"
      "-DWE_PLASMA_BUILD_TESTS=OFF"
    ];

    dontWrapQtApps = true;

    postInstall = ''
      bash "$src/tests/check_public_abi.sh" \
        "$out/share/plasma/wallpapers/io.github.weLayerd.plasma/contents/ui/plugin/libwe_plasma_plugin.so"
    '';
  };
in
rustPlatform.buildRustPackage {
  pname = "we-layerd";
  version = manifest.package.version;

  src = ../../.;

  cargoLock.lockFile = ./../../Cargo.lock;
  cargoBuildFlags = [
    "-p"
    "we-layerd"
    "-p"
    "we-gui"
    "-p"
    "we-workshop"
  ];

  nativeBuildInputs = [
    makeWrapper
    pkg-config
  ];

  buildInputs = [
    aws-lc
    cef-binary
    directx-shader-compiler
    fontconfig
    freetype
    gst_all_1.gstreamer
    gst_all_1.gst-libav
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-bad
    gst_all_1.gst-plugins-good
    gtk3
    libayatana-appindicator
    libdrm
    libglvnd
    libva
    libxkbcommon
    libpulseaudio
    lz4
    mesa
    pango
    vulkan-headers
    vulkan-loader
    wayland
    wayland-protocols
    xdotool
  ];

  preBuild = ''
    export WE_LAYERD_INSTALL_PREFIX=/usr
    export WE_LAYERD_PREBUILT_RENDERER_ROOT=${renderer}
  '';

  installPhase = ''
    mkdir -p $out/bin $out/lib $out/share/applications $out/share/icons/hicolor/scalable/apps
    mkdir -p $out/share/gnome-shell/extensions/we-layerd@aromatic $out/lib/systemd/user
    mkdir -p $out/share/plasma/wallpapers/io.github.weLayerd.plasma
    cargoTarget=target/${stdenv.hostPlatform.rust.rustcTarget}/release
    install -Dm755 "$cargoTarget/we-layerd" $out/bin/we-layerd
    install -Dm755 "$cargoTarget/we-gui" $out/bin/we-gui
    install -Dm755 "$cargoTarget/we-workshop-helper" $out/bin/we-workshop-helper
    cp -a ${renderer}/lib/. $out/lib/
    cp -a contrib/gnome-shell-extension/we-layerd@aromatic/. \
      $out/share/gnome-shell/extensions/we-layerd@aromatic/
    cp -a ${plasmaPlugin}/share/plasma/wallpapers/io.github.weLayerd.plasma/. \
      $out/share/plasma/wallpapers/io.github.weLayerd.plasma/
    install -Dm644 apps/we-gui/assets/we-gui.desktop $out/share/applications/we-gui.desktop
    install -Dm644 apps/we-gui/assets/we-gui-logo.svg \
      $out/share/icons/hicolor/scalable/apps/we-gui.svg
    install -Dm644 contrib/systemd/we-layerd.service $out/lib/systemd/user/we-layerd.service
    install -Dm644 LICENSE $out/share/licenses/we-layerd/LICENSE
    install -Dm644 ${rendererSrc}/LICENSE $out/share/licenses/we-layerd/RENDERER-LICENSE
    substituteInPlace $out/lib/systemd/user/we-layerd.service \
      --replace-fail /usr/bin/we-layerd $out/bin/we-layerd
  '';

  postFixup = ''
    gstreamerPluginPath="${lib.getLib gst_all_1.gstreamer}/lib/gstreamer-1.0:${gst_all_1.gst-plugins-base}/lib/gstreamer-1.0:${gst_all_1.gst-plugins-bad}/lib/gstreamer-1.0:${gst_all_1.gst-plugins-good}/lib/gstreamer-1.0:${gst_all_1.gst-libav}/lib/gstreamer-1.0"
    wrapProgram $out/bin/we-layerd \
      --set CEF_ROOT "${cef-binary}" \
      --prefix GST_PLUGIN_SYSTEM_PATH_1_0 : "$gstreamerPluginPath" \
      --prefix LD_LIBRARY_PATH : "${waylandRuntimeLibraryPath}"
    wrapProgram $out/bin/we-gui \
      --set CEF_ROOT "${cef-binary}" \
      --prefix GST_PLUGIN_SYSTEM_PATH_1_0 : "$gstreamerPluginPath" \
      --prefix LD_LIBRARY_PATH : "${guiRuntimeLibraryPath}"
  '';

  meta = {
    description = "Wayland daemon and GUI for Wallpaper Engine wallpapers";
    homepage = "https://github.com/Aromatic05/we-layerd";
    license = [ lib.licenses.gpl2Plus lib.licenses.gpl2Only ];
    platforms = [ "x86_64-linux" ];
    mainProgram = "we-layerd";
  };
}
