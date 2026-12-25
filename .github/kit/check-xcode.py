"""Compile two local fixtures with the unpacked Apple Silicon CLI. No device."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def project(root, sdk):
    bundle = root / "Fixture App.xcodeproj"
    schemes = bundle / "xcshareddata/xcschemes"
    schemes.mkdir(parents=True)
    # A real C app target with no package dependencies, signing team or run scripts.
    # Check the build setting as seen in the compiler, not just the CLI argument.
    (bundle / "project.pbxproj").write_text("""// !$*UTF8*$!
{
 archiveVersion = 1;
 classes = {};
 objectVersion = 56;
 objects = {
  A00000000000000000000001 = {
   isa = PBXProject;
   buildConfigurationList = A00000000000000000000002;
   compatibilityVersion = "Xcode 14.0";
   developmentRegion = en;
   knownRegions = (en, Base);
   mainGroup = A00000000000000000000003;
   productRefGroup = A00000000000000000000004;
   projectDirPath = "";
   projectRoot = "";
   targets = (A00000000000000000000005);
  };
  A00000000000000000000002 = {isa = XCConfigurationList; buildConfigurations = (A00000000000000000000006); defaultConfigurationName = Debug; };
  A00000000000000000000003 = {isa = PBXGroup; children = (A00000000000000000000007, A00000000000000000000004); sourceTree = "<group>"; };
  A00000000000000000000004 = {isa = PBXGroup; children = (A00000000000000000000008); name = Products; sourceTree = "<group>"; };
  A00000000000000000000005 = {
   isa = PBXNativeTarget;
   buildConfigurationList = A00000000000000000000009;
   buildPhases = (A0000000000000000000000A);
   buildRules = ();
   dependencies = ();
   name = Fixture;
   productName = Fixture;
   productReference = A00000000000000000000008;
   productType = "com.apple.product-type.application";
  };
  A00000000000000000000006 = {isa = XCBuildConfiguration; buildSettings = {
    SDKROOT = @SDK@;
    MACOSX_DEPLOYMENT_TARGET = 14.0;
    IPHONEOS_DEPLOYMENT_TARGET = 17.0;
  }; name = Debug; };
  A00000000000000000000007 = {isa = PBXFileReference; lastKnownFileType = sourcecode.c.c; path = main.c; sourceTree = "<group>"; };
  A00000000000000000000008 = {isa = PBXFileReference; explicitFileType = wrapper.application; path = Fixture.app; sourceTree = BUILT_PRODUCTS_DIR; };
  A00000000000000000000009 = {isa = XCConfigurationList; buildConfigurations = (A0000000000000000000000B); defaultConfigurationName = Debug; };
  A0000000000000000000000A = {isa = PBXSourcesBuildPhase; buildActionMask = 2147483647; files = (A0000000000000000000000C); runOnlyForDeploymentPostprocessing = 0; };
  A0000000000000000000000B = {isa = XCBuildConfiguration; buildSettings = {
    PRODUCT_NAME = Fixture;
    PRODUCT_BUNDLE_IDENTIFIER = dev.devkey.compilefixture;
    GENERATE_INFOPLIST_FILE = YES;
    GCC_PREPROCESSOR_DEFINITIONS = "DK_SIGNING_$(CODE_SIGNING_ALLOWED)=1";
  }; name = Debug; };
  A0000000000000000000000C = {isa = PBXBuildFile; fileRef = A00000000000000000000007; };
 };
 rootObject = A00000000000000000000001;
}
""".replace("@SDK@", sdk))
    (schemes / "Compile Only.xcscheme").write_text("""<?xml version="1.0" encoding="UTF-8"?>
<Scheme version="1.7">
  <BuildAction parallelizeBuildables="YES" buildImplicitDependencies="YES">
    <BuildActionEntries>
      <BuildActionEntry buildForRunning="YES" buildForTesting="YES" buildForProfiling="YES" buildForArchiving="YES" buildForAnalyzing="YES">
        <BuildableReference BuildableIdentifier="primary" BlueprintIdentifier="A00000000000000000000005"
          BuildableName="Fixture.app" BlueprintName="Fixture" ReferencedContainer="container:Fixture App.xcodeproj"/>
      </BuildActionEntry>
    </BuildActionEntries>
  </BuildAction>
</Scheme>
""")
    if sdk == "macosx":
        return bundle
    workspace = root / "Fixture Suite.xcworkspace"
    workspace.mkdir()
    (workspace / "contents.xcworkspacedata").write_text("""<?xml version="1.0" encoding="UTF-8"?>
<Workspace version="1.0"><FileRef location="group:Fixture App.xcodeproj"></FileRef></Workspace>
""")
    return workspace


def check(program, target, sdk, macro):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        bundle = project(root, sdk)
        source = root / "main.c"
        source.write_text(f"""#include <TargetConditionals.h>
#if !defined(__arm64__) || !{macro} || !DK_SIGNING_NO
#error unexpected platform or signing enabled
#endif
int main(void) {{ return 0; }}
""")
        override = root / "unexpected.xcconfig"
        override.write_text("CODE_SIGNING_ALLOWED = YES\n")
        env = {**os.environ, "TMPDIR": str(root) + "/", "XCODE_XCCONFIG_FILE": str(override),
               "DEVKEY_SIGNING_KEYCHAIN": "/nonexistent/private-test.keychain-db"}
        cmd = [program, target, bundle.name, "Compile Only"]

        def run(*extra):
            p = subprocess.run([*cmd, *extra], env=env, cwd=root, timeout=100, capture_output=True)
            assert not list(root.glob("devkey-prebuild-*"))
            assert not list(root.rglob("Fixture.app"))
            return p

        assert run("archive").returncode == 1
        result = run("--show-log")
        assert result.returncode == 0, (result.stdout[-2400:], result.stderr[-1400:])
        assert b"Debug build passed" in result.stdout
        source.write_text("#error DEVKEY_COMPILER_CANARY\n")
        failed = run()
        assert failed.returncode == 2 and not failed.stdout, failed
        assert b"DEVKEY_COMPILER_CANARY" not in failed.stderr and b"Xcode build failed" in failed.stderr
        visible = run("--show-log")
        assert visible.returncode == 2 and b"DEVKEY_COMPILER_CANARY" in visible.stdout + visible.stderr
        print(f"Verified {target} arm64 unsigned Debug build, compiler failure, private output and cleanup.")


if __name__ == "__main__":
    tool = Path(sys.argv[1]).resolve(strict=True)
    check(tool, "mac", "macosx", "TARGET_OS_OSX")
    check(tool, "iphone", "iphoneos", "TARGET_OS_IOS")
