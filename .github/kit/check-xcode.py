"""Compile two local fixtures with the unpacked Apple Silicon CLI. No device."""
import os
import plistlib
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
   targets = (A00000000000000000000005, B00000000000000000000001);
  };
  A00000000000000000000002 = {isa = XCConfigurationList; buildConfigurations = (A00000000000000000000006); defaultConfigurationName = Debug; };
  A00000000000000000000003 = {isa = PBXGroup; children = (A00000000000000000000007, B00000000000000000000002, A00000000000000000000004); sourceTree = "<group>"; };
  A00000000000000000000004 = {isa = PBXGroup; children = (A00000000000000000000008, B00000000000000000000003); name = Products; sourceTree = "<group>"; };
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
  B00000000000000000000001 = {
    isa = PBXNativeTarget;
    buildConfigurationList = B00000000000000000000004;
    buildPhases = (B00000000000000000000005, B00000000000000000000008);
    buildRules = ();
    dependencies = ();
    name = FixtureTests;
    productName = FixtureTests;
    productReference = B00000000000000000000003;
    productType = "com.apple.product-type.bundle.unit-test";
  };
  B00000000000000000000002 = {isa = PBXFileReference; lastKnownFileType = sourcecode.c.objc; path = FixtureTests.m; sourceTree = "<group>"; };
  B00000000000000000000003 = {isa = PBXFileReference; explicitFileType = wrapper.cfbundle; path = FixtureTests.xctest; sourceTree = BUILT_PRODUCTS_DIR; };
  B00000000000000000000004 = {isa = XCConfigurationList; buildConfigurations = (B00000000000000000000006); defaultConfigurationName = Debug; };
  B00000000000000000000005 = {isa = PBXSourcesBuildPhase; buildActionMask = 2147483647; files = (B00000000000000000000007); runOnlyForDeploymentPostprocessing = 0; };
  B00000000000000000000006 = {isa = XCBuildConfiguration; buildSettings = {
    PRODUCT_NAME = FixtureTests;
    PRODUCT_BUNDLE_IDENTIFIER = dev.devkey.compilefixture.tests;
    GENERATE_INFOPLIST_FILE = YES;
    CLANG_ENABLE_MODULES = YES;
    GCC_PREPROCESSOR_DEFINITIONS = "DK_SIGNING_$(CODE_SIGNING_ALLOWED)=1";
  }; name = Debug; };
  B00000000000000000000007 = {isa = PBXBuildFile; fileRef = B00000000000000000000002; };
  B00000000000000000000008 = {isa = PBXFrameworksBuildPhase; buildActionMask = 2147483647; files = (); runOnlyForDeploymentPostprocessing = 0; };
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
      <BuildActionEntry buildForRunning="NO" buildForTesting="YES" buildForProfiling="NO" buildForArchiving="NO" buildForAnalyzing="NO">
        <BuildableReference BuildableIdentifier="primary" BlueprintIdentifier="B00000000000000000000001"
          BuildableName="FixtureTests.xctest" BlueprintName="FixtureTests" ReferencedContainer="container:Fixture App.xcodeproj"/>
      </BuildActionEntry>
    </BuildActionEntries>
  </BuildAction>
  <TestAction buildConfiguration="Debug" selectedDebuggerIdentifier="Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier="Xcode.DebuggerFoundation.Launcher.LLDB" shouldUseLaunchSchemeArgsEnv="YES">
    <Testables>
      <TestableReference skipped="NO">
        <BuildableReference BuildableIdentifier="primary" BlueprintIdentifier="B00000000000000000000001"
          BuildableName="FixtureTests.xctest" BlueprintName="FixtureTests" ReferencedContainer="container:Fixture App.xcodeproj"/>
      </TestableReference>
    </Testables>
  </TestAction>
  <ArchiveAction buildConfiguration="Debug" revealArchiveInOrganizer="NO"/>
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


def inspect_unsigned(root, bundle, target):
    # Confirm the Xcode layout assumptions independently, using the same C fixture.
    # No certificate, developer account, interactive desktop or deployment.
    mac = target == "mac"
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        archive = Path(tmp) / "Layout.xcarchive"
        cmd = ["/usr/bin/xcodebuild", "-project" if mac else "-workspace", str(bundle),
               "-scheme", "Compile Only", "-configuration", "Debug", "-destination",
               "generic/platform=macOS" if mac else "generic/platform=iOS",
               "-derivedDataPath", str(Path(tmp)/"DerivedData"), "-disableAutomaticPackageResolution",
               "-skipPackageUpdates", "-archivePath", str(archive), "ARCHS=arm64",
               "CODE_SIGNING_ALLOWED=NO", "archive"]
        result = subprocess.run(cmd, cwd=root, timeout=120, stdin=subprocess.DEVNULL, capture_output=True)
        assert result.returncode == 0, (result.stdout[-2400:], result.stderr[-1400:])
        props = plistlib.loads((archive/"Info.plist").read_bytes())["ApplicationProperties"]
        assert props["ApplicationPath"] == "Applications/Fixture.app", sorted(props)
        assert props["CFBundleIdentifier"] == "dev.devkey.compilefixture", sorted(props)
        app = archive/"Products"/props["ApplicationPath"]
        assert not app.is_symlink() and list(app.parent.iterdir()) == [app]
        info = plistlib.loads(((app/"Contents" if mac else app)/"Info.plist").read_bytes())
        assert info["CFBundleIdentifier"] == props["CFBundleIdentifier"]
        assert info["CFBundlePackageType"] == "APPL"
        assert info["DTPlatformName"] == ("macosx" if mac else "iphoneos")
        print(f"Verified {target} unsigned archive layout with Xcode. Signing untested.")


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
        tests = root / "FixtureTests.m"
        tests.write_text(f"""#import <XCTest/XCTest.h>
#import <TargetConditionals.h>
#if !defined(__arm64__) || !{macro} || !DK_SIGNING_NO
#error unexpected testing platform or signing enabled
#endif
@interface FixtureTests : XCTestCase
@end
@implementation FixtureTests
- (void)testMustNeverRun {{ XCTFail(@"compile only"); }}
@end
""")
        override = root / "unexpected.xcconfig"
        override.write_text("CODE_SIGNING_ALLOWED = YES\n")
        env = {**os.environ, "TMPDIR": str(root) + "/", "XCODE_XCCONFIG_FILE": str(override),
               "DEVKEY_SIGNING_KEYCHAIN": "/nonexistent/private-test.keychain-db"}
        cmd = [program, target, bundle.name, "Compile Only"]

        def run(*extra):
            p = subprocess.run([*cmd, *extra], env=env, cwd=root, timeout=100, capture_output=True)
            assert not list(root.glob("devkey-prebuild-*"))
            for pattern in ("Fixture.app", "*.xctestrun", "FixtureTests.xctest"):
                assert not list(root.rglob(pattern))
            return p

        archiver = program.with_name("devkey-xcode-archive")
        out = root / "New.xcarchive"
        flags = [archiver, target, bundle.name, "Compile Only", "dev.devkey.compilefixture", out]
        denied = {**env, "DEVKEY_MAC_IDENTITY": "Apple Development: PRIVATE_TEST",
                  "DEVKEY_IOS_IDENTITY": "Apple Development: PRIVATE_TEST"}
        for extra, code in [([], 1), (["--wait-desktop"], 2), (["--wait-desktop", "install"], 1),
                            (["--wait-default-desktop"], 2), (["--wait-default-desktop","--wait-desktop"], 1)]:
            p = subprocess.run([*flags, *extra], env=denied, cwd=root, timeout=10, capture_output=True)
            assert p.returncode == code and not out.exists() and not list(root.glob("devkey-prebuild-*"))
            assert b"PRIVATE_TEST" not in p.stdout + p.stderr and b"private-test.keychain" not in p.stderr
            if code == 2:
                assert b"DEVKEY_SIGNING_KEYCHAIN" in p.stderr
        print(f"Verified {target} archive CLI rejects missing consent, unavailable keychain and extra actions.")
        inspect_unsigned(root, bundle, target)
        assert run("archive").returncode == 1
        result = run("--show-log")
        assert result.returncode == 0, (result.stdout[-2400:], result.stderr[-1400:])
        assert b"Debug build passed" in result.stdout
        assert run("--build-tests", "test").returncode == 1
        built = run("--build-tests", "--show-log")
        assert built.returncode == 0, (built.stdout[-3000:], built.stderr[-1600:])
        assert b"Debug build-for-testing passed" in built.stdout and b"Tests not run" in built.stdout
        tests.write_text("#error DEVKEY_TEST_ONLY_CANARY\n")
        assert run().returncode == 0
        test_failure = run("--build-tests")
        assert test_failure.returncode == 2 and not test_failure.stdout
        assert b"DEVKEY_TEST_ONLY_CANARY" not in test_failure.stderr
        assert b"Xcode build failed" in test_failure.stderr
        print(f"Verified {target} build-for-testing, test manifest and isolated test-only compilation failure.")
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
