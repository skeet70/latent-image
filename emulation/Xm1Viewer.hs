module Xm1Viewer where

import Control.Exception (IOException, catch, displayException)
import Control.Monad (when)
import Emulation.EmulatorSlot (reexecInSlot, slotPolicyFromEnvironment)
import Emulation.Ff80Rehearsal (runFujiModRehearsal)
import Emulation.ViewerRuntime (DefaultRuntime (..), Firmware (..), FixedSceneFrame, Python (..), Runtime (..), StagedRuntime (..), StockOriginal (..), Workspace (..), fixedSceneFrameArguments, parseFixedSceneFrame, require, resolve, stageViewerRuntime, stagedFirmwarePath, validateFirmware)
import qualified Emulation.ViewerRuntime as ViewerRuntime
import FujiModPaths (fujimodRamPushBridge, fujimodRun)
import FujiAF.RamPush (Payload, bankModalRenderFramePayload, emulatorExperimentPayload)
import Xm1RamPushE2E (AllowlistPolicy (..), AttachHold (..), BootMode (..), CardMode (..), E2ESettings (..), EmulationRuntime (..), FujiModBridge (..), LzDiagnostics (..), ModalDiagnostic (..), ModalLifetimeGuard (..), OverrideReason (..), PushMode (..), RamCapture (..), RelinkMode (..), ResetObservation (..), StackObservation, SymbolRead, UiConversionProfile (..), bankD3Payload, bankModal75Payload, bankModalEnginePayload, bankModalRenderPayload, bankModalValuePayload, bankLifecyclePayload, bankModalLifecyclePayload, classicChromeIconPayload, classicChromePayload, loadModalOwnedPackage, noLzDiagnostics, parseStackObservation, parseSymbolRead, runMenuCrawlE2E, runMenuObserveE2E, runRamDiffE2E, runRamPushE2E, warmAttachCheckpoint)
import qualified Xm1RamPushE2E as RamE2E
import Data.List (isPrefixOf, nub)
import Data.Maybe (isJust, isNothing)
import Data.Char (isAscii, isAlphaNum)
import qualified Data.Text as T
import qualified Data.ByteString as B
import Emulation.ComposedUnit (ComposedImage, bindComposedImage, composedPresentationSites)
import Emulation.PresentationSites (PresentationSites)
import Data.Word (Word16)
import System.Directory (canonicalizePath, doesDirectoryExist, doesFileExist, listDirectory, pathIsSymbolicLink)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>), dropExtension, splitDirectories, takeDirectory, takeFileName)
import System.IO (hFlush, hPutStrLn, stderr, stdout)
import System.Posix.Files (getFileStatus, isRegularFile)
import System.Posix.Process (executeFile)
import System.Process (callProcess)
import Numeric (readHex)
import Text.Read (readMaybe)

newtype VirtualSDImage = VirtualSDImage FilePath deriving (Eq)
newtype InstalledNand = InstalledNand FilePath deriving (Eq)
newtype ReceiptDirectory = ReceiptDirectory FilePath deriving (Eq)
newtype TrajectoryFile = TrajectoryFile FilePath deriving (Eq)
newtype Port = Port Word16

data Bind = IPv4Loopback

data CardSelection = WithCard | WithoutCard deriving (Eq)

data RuntimeChoice = RetainedChoice | FujiModChoice deriving (Eq)
newtype FujiModRunFile = FujiModRunFile FilePath deriving (Eq)

-- | The RAM payload `--ram-push-e2e` pushes.
newtype ExperimentName = ExperimentName String deriving (Eq)
data RamPayloadChoice = BankD3Choice | BankModal75Choice | BankLifecycleChoice | BankModalLifecycleChoice | ClassicChromeChoice | ClassicChromeIconChoice | ExperimentChoice ExperimentName deriving (Eq)

-- | The render seams an owned engine role publishes.
data RenderOwnership = RetainedRender | OwnedRenderSeams | OwnedRenderFrameStep deriving (Eq, Show)

data Options = Options
  { workspaceOption :: Maybe Workspace
  , outputOption :: Maybe Runtime
  , firmwareOption :: Maybe Firmware
  , virtualSDImageOption :: Maybe VirtualSDImage
  , installedNandOption :: Maybe InstalledNand
  , receiptDirectoryOption :: Maybe ReceiptDirectory
  , ff80RehearsalOption :: Bool
  , ramPushE2EOption :: Bool
  , relinkModeOption :: RelinkMode
  , allowlistOverrideOption :: Maybe OverrideReason
  , bootModeOption :: BootMode
  , segmentsOption :: Maybe [T.Text]
  , pushModeOption :: PushMode
  , trajectoriesOption :: Maybe TrajectoryFile
  , ramPayloadOption :: RamPayloadChoice
  , readSymbolsOption :: [SymbolRead]
  , attachHoldOption :: AttachHold
  , uiConversionProfileOption :: UiConversionProfile
  , fixedSceneFrameOption :: Maybe FixedSceneFrame
  , cardModeOption :: CardSelection
  , runtimeOption :: RuntimeChoice
  , portOption :: Port
  , bindOption :: Bind
  , warmCheckpointOption :: Bool
  , modalDiagnosticOption :: ModalDiagnostic
  , modalLifetimeGuardOption :: ModalLifetimeGuard
  , runDocumentOption :: Maybe FujiModRunFile
  , modal75ArchiveOption :: Maybe FilePath
  , modal75RetiredOption :: Maybe FilePath
  , prelinkedModalOption :: Maybe FilePath
  , menuEngineOwnedOption :: Bool
  , renderOwnershipOption :: RenderOwnership
  , menuValueOwnedOption :: Bool
  , screenProbeOption :: Maybe ScreenProbe
  , propertyAllocationKeeperOption :: Bool
  , allocationImage4Option :: Maybe FilePath
  , allocationContractOption :: Maybe FilePath
  , afOwnershipPlanOption :: Maybe FilePath
  , afOwnershipControlOption :: Bool
  , ramCaptureOption :: RamCapture
  , composedElfOption :: Maybe FilePath
  , composedPublicationsOption :: Maybe FilePath
  , stackObservationOption :: Maybe StackObservation
  , resetObservationOption :: Maybe FilePath
  , lzDiagnosticsOption :: LzDiagnostics
  , sdRamImageOption :: Maybe FilePath
  , committedNandOption :: Bool
  }

-- | A no-install observation that drives its own keys from held snapshots, with its config path.
data ScreenProbe = MenuCrawlProbe FilePath | RamDiffProbe FilePath | MenuObserveProbe FilePath deriving (Eq)

data Command = Help | Validate Firmware | Launch Options

usage :: String
usage = unlines
  [ "Usage: bazel run //emulation:xm1-viewer -- [options]"
  , ""
  , "Boot the preserved X-M1 1.50 emulator and serve its real framebuffer."
  , "Host-only: no camera or card-reader I/O. Runtime files stay under private-data/."
  , ""
  , "  --help                 Show this help without staging or opening inputs"
  , "  --port PORT            Loopback port, 0 chooses an available port (default: 0)"
  , "  --bind ADDRESS         127.0.0.1 or localhost (default: 127.0.0.1)"
  , "  --workspace PATH       Repository root (default: BUILD_WORKSPACE_DIRECTORY)"
  , "  --output PATH          Fresh runtime directory under workspace/private-data/"
  , "  --firmware PATH        Stock or modified X-M1 1.50-compatible DAT input"
  , "  --sd-card-image PATH   Regular raw virtual-card image beneath private-data/"
  , "  --ff80-rehearsal       Run our Haskell service client against pinned FujiMod"
  , "  --ram-push-e2e        Run allocation, relink, install, bank UI and unload in emulation"
  , "  --property-allocation-keeper  Allocate the typed 253056-byte property layout, then hold this session"
  , "                         Requires --cardless --fujimod --fresh-boot, firmware, NAND and fresh receipt"
  , "                         No install, relink or trajectory. Emits keeper-ready JSON with session_id."
  , "                         stdin: status SESSION_ID, readback SESSION_ID, stop SESSION_ID (one per line)"
  , "                         stop destroys the emulator; EOF, invalid input or changed readback fails closed"
  , "  --allocation-image4 PATH  Exact admitted full02 decoded image4 sidecar (allocation keeper only)"
  , "  --allocation-contract PATH  Exact admitted full02 composition contract (allocation keeper only)"
  , "  --cardless             --ram-push-e2e: boot the installed DAT and adjustment NAND with no SD"
  , "                         card through the cardless RAM-push bridge"
  , "  --fujimod              Run RAM-push E2E or the closed ff80 rehearsal on pinned FujiMod"
  , "  --unreviewed-relink    --ram-push-e2e: relink and push without the compiled source-identity"
  , "                         and publication-contract pins; the receipt records the mode"
  , "  --allowlist-override REASON"
  , "                         --unreviewed-relink: push a bank whose ELF fails the allowlist check;"
  , "                         the receipt records the reason and every violation"
  , "  --fresh-boot           --ram-push-e2e: cold boot and replace the keyed attach checkpoint"
  , "  --warm-checkpoint      --ram-push-e2e: restore or cold-boot and save the keyed attach checkpoint,"
  , "                         then stop; needs no --receipt-output or trajectories"
  , "  --segments A,B         --ram-push-e2e: run each named trajectory segment, with the segments it"
  , "                         requires, in its own process from the post-install checkpoint"
  , "  --installed-nand PATH  Committed f7=1 NAND input for --ff80-rehearsal"
  , "  --receipt-output PATH  Fresh receipt directory beneath private-data/"
  , "  --flash-candidate      --ram-push-e2e: boot the supplied firmware and run segments without a RAM push"
  , "                         --cardless --fujimod also accepts stock firmware for no-install observations"
  , "  --composed-elf PATH    --ram-push-e2e: fresh-boot --firmware as a composed fixed image whose render unit"
  , "                         is this bank ELF's, guard its stock bodies, trace its modal dispatcher and read"
  , "                         its engine stack and halt record over the whole --trajectories route"
  , "                         Requires --composed-publications, --fujimod --fresh-boot, and --cardless or"
  , "                         --sd-card-image"
  , "  --composed-publications PATH  The composed image's staged publications.json"
  , "  --no-push              --ram-push-e2e: fresh-boot --firmware alone, with no package or push, and observe the"
  , "                         whole --trajectories route under the composed route's fixed watch with the stock"
  , "                         settings writers; requires --fujimod --fresh-boot, and --cardless or --sd-card-image"
  , "  --stack-observation JSON  With --composed-elf or --no-push: observe the task stack"
  , "                         {\"stack\":[LOW,HIGH],\"band\":[LOW,HIGH],\"paint\":BYTE} from reset: the lowest sp inside"
  , "                         the stack and the stores into the paint band, reported at menu readiness and at the"
  , "                         route's end in e2e-stack-observation.json"
  , "  --reset-observation SPEC  With --composed-elf or --no-push: the bridge's reset observation SPEC from reset to"
  , "                         attach; its record is reset-observation.json and the hits of its sites up to menu"
  , "                         readiness are e2e-reset-trace-hits.json"
  , "  --modal-observation    Opt-in stock FILMSIM canonical permit and physical writer audit"
  , "                         Requires --ram-push-e2e --cardless --fujimod --flash-candidate"
  , "  --menu-crawl PATH      Crawl the stock screens from held snapshots with a crawl config"
  , "                         Requires --ram-push-e2e --cardless --fujimod --flash-candidate"
  , "  --ram-diff PATH        Find the guest words one key toggles on one screen, with a RAM diff config"
  , "                         Requires --ram-push-e2e --cardless --fujimod --flash-candidate"
  , "  --menu-observe PATH    Trace one key press on one screen with sites and a write watch"
  , "                         Requires --ram-push-e2e --cardless --fujimod --flash-candidate"
  , "  --modal-lifetime-guard Opt-in continuous publication-to-unload guard for the default 223 bank"
  , "                         Requires --ram-push-e2e --cardless --fujimod --unreviewed-relink,"
  , "                         enforced allowlist, a full nonsegmented route and successful unload"
  , "                         Refuses --modal-observation, --flash-candidate, --warm-checkpoint and other payloads"
  , "  --af-ownership-plan FILE Installed AF diagnostic plan; requires the continuous modal lifetime guard"
  , "  --af-ownership-control Observer-disabled arm; requires --af-ownership-plan and --fresh-boot"
  , "  --classic-chrome       --ram-push-e2e: push the Classic Chrome payload in place of the recipe bank and D3"
  , "  --classic-chrome-icon  --ram-push-e2e: push the Classic Chrome payload with its icon and live-view words"
  , "  --experiment NAME      --ram-push-e2e: push experiments/NAME with no card unless --sd-card-image is supplied"
  , "  --ram-push-modal-scoped Select the separate unqualified 224-publication scoped modal bank"
  , "                         Requires --ram-push-e2e --cardless --fujimod --unreviewed-relink"
  , "                         Automatically guards the full nonsegmented route through successful unload"
  , "  --modal75-owned-archive PATH  With --ram-push-modal-scoped: link this bank Rust archive (built"
  , "                         with --cfg rb_modal75_owned) instead of the runfiles bank-modal archive"
  , "  --modal75-retired PATH Retired stock extents the continuous guard refuses to see fetched"
  , "                         (required with --modal75-owned-archive)"
  , "  --modal75-prelinked DIR  With --modal75-owned-archive: use the runtime, ELF and manifest"
  , "                         relinked outside the emulator scope; the allocation must match them"
  , "  --menu-engine-owned    With --modal75-owned-archive: link the archive (built also with"
  , "                         --cfg rb_menu_engine_owned) into the 225-publication bank that"
  , "                         publishes the owned menu engine at 0xbf95c8"
  , "  --render-owned         With --menu-engine-owned: publish the three owned render seams (228 publications)"
  , "  --render-frame-owned   With --menu-engine-owned and --modal75-prelinked: publish the three render seams"
  , "                         and the owned VGLIB frame step at 0x006d7920 (229 publications); excludes"
  , "                         --render-owned. The FujiMod frame tracker accepts the package's published"
  , "                         branch and owned sites from render-frame-record.json and its manifest"
  , "  --menu-value-owned     With --menu-engine-owned: publish the owned value seam at 0x00d50084"
  , "                         (226 publications); excludes owned render"
  , "  --ram-push-lifecycle   Select the unqualified 226-publication lifecycle variant"
  , "                         Cannot combine with the continuously guarded --ram-push-modal-scoped route"
  , "                         Requires --ram-push-e2e --fujimod --unreviewed-relink"
  , "                         Virtual-card capture requires a terminal save_lifecycle trajectory"
  , "  --fujimod-run-document PATH  Select a run document for the FujiMod RAM-push e2e"
  , "  --read SYMBOL[:LENGTH] Read an experiment export after its trajectory (repeatable; default LENGTH 64)"
  , "  --attach-hold-q        --ram-push-e2e: hold Q across the attach edge of every boot (USB-toggle candidates)"
  , "  --trajectories PATH    --ram-push-e2e trajectory file (default: emulation/ram-push-e2e-trajectories.json,"
  , "                         emulation/ram-push-cc-e2e-trajectories.json with --classic-chrome,"
  , "                         emulation/ram-push-cc-icon-e2e-trajectories.json with --classic-chrome-icon,"
  , "                         or emulation/ui-trajectories.json with --flash-candidate)"
  , "  --ui-conversion-profile PROFILE"
  , "                         declared-ui-cpu-fallback (default) or strict; also the profile a"
  , "                         --ram-push-e2e session boots and keys its attach checkpoint with."
  , "                         The fallback is an unmeasured UI-only model."
  , "  --fixed-scene-frame N  Pin every scene render to the positive frame index N for the run"
  , "                         instead of the advancing synthetic source; unselected by default"
  , "  --capture-ram          --ram-push-e2e --fujimod: each capture also writes guest physical RAM"
  , "                         [0, 0x4000000) to screenshots/LABEL.ram.bin and its SHA-256 to the shot"
  , "  --lz-clock-gate        --ram-push-e2e --fujimod: stop on any 0xfff43000 engine register access while"
  , "                         engine clock enable 0xfff88030 bit 2 is clear"
  , "  --lz-withhold-destination 0xADDR"
  , "                         --ram-push-e2e --fujimod: never complete an LZ job programmed with destination ADDR"
  , "  --sd-ram-image FFBOOT  With --composed-elf or --no-push: swap this //recovery:build-sd-ram-image ffboot.bin in"
  , "                         at the ROM handoff; --firmware then supplies only the NAND. The bridge's NAND command"
  , "                         watch receipt is sd-ram-image.json in the runtime's bridge output"
  , "  --committed-nand       With --composed-elf or --no-push: --installed-nand is a committed NAND export whose"
  , "                         settings are programmed, not an adjustment NAND"
  , ""
  , "Default DAT: private-data/firmware/x-m1-1.50/FWUP0002.DAT"
  , "Source: emulation/xm1-upstream; native engine and Python come from devenv."
  , "ROM: the owner-captured X-M1 16 KiB block; its profile fixes the expected identity."
  ]

parseCommand :: [String] -> IO Command
parseCommand ["--validate-firmware", path]
  | path /= "--help" = pure (Validate (Firmware path))
parseCommand args
  | "--help" `elem` args = pure Help
  | otherwise = Launch <$> go defaults args
  where
    defaults = Options Nothing Nothing Nothing Nothing Nothing Nothing False False ReviewedRelink Nothing CheckpointedBoot Nothing RamPush Nothing BankD3Choice [] NoAttachHold DeclaredUiCpuFallback Nothing WithCard RetainedChoice (Port 0) IPv4Loopback False NoModalDiagnostic NoModalLifetimeGuard Nothing Nothing Nothing Nothing False RetainedRender False Nothing False Nothing Nothing Nothing False NoRamCapture Nothing Nothing Nothing Nothing noLzDiagnostics Nothing False
    go options [] = validateModalLifetimeOptions options >> validateAllocationKeeperOptions options >> validateNoPushOptions options >> validateComposedOptions options >> validateStackObservationOptions options >> validateSdRamImageOptions options >> pure options
    go options ("--sd-ram-image" : value : rest) = do
      require (not (null value) && sdRamImageOption options == Nothing) "--sd-ram-image takes one nonempty path and may appear only once"
      go options { sdRamImageOption = Just value } rest
    go options ("--committed-nand" : rest) = do
      require (not (committedNandOption options)) "--committed-nand may appear only once"
      go options { committedNandOption = True } rest
    go options ("--stack-observation" : value : rest) = do
      require (stackObservationOption options == Nothing) "--stack-observation may appear only once"
      observation <- either (ioError . userError . ("--stack-observation: " ++)) pure (parseStackObservation value)
      go options { stackObservationOption = Just observation } rest
    go options ("--reset-observation" : value : rest) = do
      require (not (null value) && resetObservationOption options == Nothing) "--reset-observation takes one nonempty path and may appear only once"
      go options { resetObservationOption = Just value } rest
    go options ("--composed-elf" : value : rest) = do
      require (not (null value) && composedElfOption options == Nothing) "--composed-elf takes one nonempty path and may appear only once"
      go options { composedElfOption = Just value } rest
    go options ("--composed-publications" : value : rest) = do
      require (not (null value) && composedPublicationsOption options == Nothing) "--composed-publications takes one nonempty path and may appear only once"
      go options { composedPublicationsOption = Just value } rest
    go options ("--port" : value : rest) = do
      port <- case readMaybe value :: Maybe Integer of
        Just number | number >= 0 && number <= 65535 -> pure (Port (fromInteger number))
        _ -> ioError (userError "--port must be an integer from 0 to 65535")
      go options { portOption = port } rest
    go options ("--bind" : value : rest) = do
      require (value `elem` ["127.0.0.1", "localhost"]) "--bind must be 127.0.0.1 or localhost"
      go options { bindOption = IPv4Loopback } rest
    go options ("--workspace" : value : rest) = do
      require (not (null value)) "--workspace must be nonempty"
      go options { workspaceOption = Just (Workspace value) } rest
    go options ("--output" : value : rest) = do
      require (not (null value)) "--output must be nonempty"
      go options { outputOption = Just (Runtime value) } rest
    go options ("--firmware" : value : rest) = do
      require (not (null value)) "--firmware must be nonempty"
      go options { firmwareOption = Just (Firmware value) } rest
    go options ("--sd-card-image" : value : rest) = do
      require (not (null value)) "--sd-card-image must be nonempty"
      go options { virtualSDImageOption = Just (VirtualSDImage value) } rest
    go options ("--cardless" : rest) =
      go options { cardModeOption = WithoutCard } rest
    go options ("--fujimod" : rest) =
      go options { runtimeOption = FujiModChoice } rest
    go options ("--fujimod-run-document" : value : rest) = do
      require (not (null value)) "--fujimod-run-document must be nonempty"
      go options { runDocumentOption = Just (FujiModRunFile value) } rest
    go options ("--ff80-rehearsal" : rest) =
      go options { ff80RehearsalOption = True } rest
    go options ("--ram-push-e2e" : rest) =
      go options { ramPushE2EOption = True } rest
    go options ("--property-allocation-keeper" : rest) = do
      require (not (propertyAllocationKeeperOption options)) "--property-allocation-keeper may appear only once"
      go options { propertyAllocationKeeperOption = True } rest
    go options ("--allocation-image4" : value : rest) = do
      require (not (null value) && allocationImage4Option options == Nothing) "--allocation-image4 requires one nonempty path"
      go options { allocationImage4Option = Just value } rest
    go options ("--allocation-contract" : value : rest) = do
      require (not (null value) && allocationContractOption options == Nothing) "--allocation-contract requires one nonempty path"
      go options { allocationContractOption = Just value } rest
    go options ("--unreviewed-relink" : rest) =
      go options { relinkModeOption = UnreviewedRelink EnforceAllowlist } rest
    go options ("--allowlist-override" : value : rest) = do
      require (not (null value)) "--allowlist-override needs a reason"
      go options { allowlistOverrideOption = Just (OverrideReason value) } rest
    go options ("--fresh-boot" : rest) =
      go options { bootModeOption = FreshBoot } rest
    go options ("--warm-checkpoint" : rest) =
      go options { warmCheckpointOption = True } rest
    go options ("--segments" : value : rest) = do
      let names = filter (not . T.null) (T.splitOn (T.singleton ',') (T.pack value))
      require (not (null names) && nub names == names) "--segments must name distinct segments"
      go options { segmentsOption = Just names } rest
    go options ("--flash-candidate" : rest) = do
      require (pushModeOption options == RamPush) "--flash-candidate may appear only once"
      go options { pushModeOption = FlashCandidate } rest
    go options ("--no-push" : rest) = do
      require (pushModeOption options == RamPush) "--no-push may appear only once and excludes --flash-candidate"
      go options { pushModeOption = NoPushBoot } rest
    go options ("--modal-observation" : rest) = do
      require (modalDiagnosticOption options == NoModalDiagnostic) "--modal-observation may appear only once"
      go options { modalDiagnosticOption = RetainedFilmModalDiagnostic } rest
    go options ("--menu-crawl" : value : rest) = do
      require (not (null value) && screenProbeOption options == Nothing) "--menu-crawl takes one nonempty config path and excludes the other screen probes"
      go options { screenProbeOption = Just (MenuCrawlProbe value) } rest
    go options ("--ram-diff" : value : rest) = do
      require (not (null value) && screenProbeOption options == Nothing) "--ram-diff takes one nonempty config path and excludes the other screen probes"
      go options { screenProbeOption = Just (RamDiffProbe value) } rest
    go options ("--menu-observe" : value : rest) = do
      require (not (null value) && screenProbeOption options == Nothing) "--menu-observe takes one nonempty config path and excludes the other screen probes"
      go options { screenProbeOption = Just (MenuObserveProbe value) } rest
    go options ("--af-ownership-plan" : value : rest) = do
      require (not (null value) && afOwnershipPlanOption options == Nothing) "--af-ownership-plan takes one nonempty path and may appear only once"
      go options { afOwnershipPlanOption = Just value } rest
    go options ("--af-ownership-control" : rest) = do
      require (not (afOwnershipControlOption options)) "--af-ownership-control may appear only once"
      go options { afOwnershipControlOption = True } rest
    go options ("--capture-ram" : rest) = do
      require (ramCaptureOption options == NoRamCapture) "--capture-ram may appear only once"
      go options { ramCaptureOption = CaptureRam } rest
    go options ("--lz-clock-gate" : rest) = do
      require (not (lzClockGate (lzDiagnosticsOption options))) "--lz-clock-gate may appear only once"
      go options { lzDiagnosticsOption = (lzDiagnosticsOption options) { lzClockGate = True } } rest
    go options ("--lz-withhold-destination" : value : rest) = do
      address <- case value of
        '0' : 'x' : digits | not (null digits), length digits <= 8, [(word, "")] <- readHex digits -> pure word
        _ -> ioError (userError "--lz-withhold-destination takes a 0x-hex 32-bit address")
      require (lzWithheldDestination (lzDiagnosticsOption options) == Nothing) "--lz-withhold-destination may appear only once"
      go options { lzDiagnosticsOption = (lzDiagnosticsOption options) { lzWithheldDestination = Just address } } rest
    go options ("--modal-lifetime-guard" : rest) = do
      require (modalLifetimeGuardOption options == NoModalLifetimeGuard) "--modal-lifetime-guard may appear only once"
      go options { modalLifetimeGuardOption = ContinuousModalLifetimeGuard } rest
    go options ("--ram-push-modal-scoped" : rest) = do
      selected <- case ramPayloadOption options of
        BankD3Choice -> pure BankModal75Choice
        BankLifecycleChoice -> pure BankModalLifecycleChoice
        _ -> ioError (userError "--ram-push-modal-scoped requires a bank selection and may appear only once")
      go options { ramPayloadOption = selected } rest
    go options ("--ram-push-lifecycle" : rest) = do
      selected <- case ramPayloadOption options of
        BankD3Choice -> pure BankLifecycleChoice
        BankModal75Choice -> pure BankModalLifecycleChoice
        _ -> ioError (userError "--ram-push-lifecycle requires a bank selection and may appear only once")
      go options { ramPayloadOption = selected } rest
    go options ("--classic-chrome" : rest) = do
      require (ramPayloadOption options == BankD3Choice) "RAM payload selections are exclusive"
      go options { ramPayloadOption = ClassicChromeChoice } rest
    go options ("--classic-chrome-icon" : rest) = do
      require (ramPayloadOption options == BankD3Choice) "RAM payload selections are exclusive"
      go options { ramPayloadOption = ClassicChromeIconChoice } rest
    go options ("--experiment" : value : rest) = do
      require (not (null value) && all (\char -> isAscii char && (isAlphaNum char || char `elem` "_-")) value)
        "--experiment must be a directory name containing only ASCII letters, digits, underscores and hyphens"
      require (ramPayloadOption options == BankD3Choice) "RAM payload selections are exclusive"
      go options { ramPayloadOption = ExperimentChoice (ExperimentName value) } rest
    go options ("--read" : value : rest) = do
      request <- either (ioError . userError) pure (parseSymbolRead value)
      go options { readSymbolsOption = readSymbolsOption options ++ [request] } rest
    go options ("--attach-hold-q" : rest) =
      go options { attachHoldOption = AttachHoldQ } rest
    go options ("--installed-nand" : value : rest) = do
      require (not (null value)) "--installed-nand must be nonempty"
      go options { installedNandOption = Just (InstalledNand value) } rest
    go options ("--receipt-output" : value : rest) = do
      require (not (null value)) "--receipt-output must be nonempty"
      go options { receiptDirectoryOption = Just (ReceiptDirectory value) } rest
    go options ("--trajectories" : value : rest) = do
      require (not (null value)) "--trajectories must be nonempty"
      go options { trajectoriesOption = Just (TrajectoryFile value) } rest
    go options ("--ui-conversion-profile" : value : rest) = do
      profile <- case value of
        "strict" -> pure StrictUiConversion
        "declared-ui-cpu-fallback" -> pure DeclaredUiCpuFallback
        _ -> ioError (userError "--ui-conversion-profile must be strict or declared-ui-cpu-fallback")
      go options { uiConversionProfileOption = profile } rest
    go options ("--fixed-scene-frame" : value : rest) = do
      frame <- either (ioError . userError) pure (parseFixedSceneFrame value)
      go options { fixedSceneFrameOption = Just frame } rest
    go options ("--modal75-owned-archive" : value : rest) = do
      require (not (null value) && modal75ArchiveOption options == Nothing) "--modal75-owned-archive must be nonempty and appear once"
      go options { modal75ArchiveOption = Just value } rest
    go options ("--modal75-retired" : value : rest) = do
      require (not (null value) && modal75RetiredOption options == Nothing) "--modal75-retired must be nonempty and appear once"
      go options { modal75RetiredOption = Just value } rest
    go options ("--modal75-prelinked" : value : rest) = do
      require (not (null value) && prelinkedModalOption options == Nothing) "--modal75-prelinked must be nonempty and appear once"
      go options { prelinkedModalOption = Just value } rest
    go options ("--menu-engine-owned" : rest) = do
      require (not (menuEngineOwnedOption options)) "--menu-engine-owned may appear only once"
      go options { menuEngineOwnedOption = True } rest
    go options ("--render-owned" : rest) = do
      require (renderOwnershipOption options == RetainedRender) "--render-owned and --render-frame-owned select owned render once"
      go options { renderOwnershipOption = OwnedRenderSeams } rest
    go options ("--render-frame-owned" : rest) = do
      require (renderOwnershipOption options == RetainedRender) "--render-owned and --render-frame-owned select owned render once"
      go options { renderOwnershipOption = OwnedRenderFrameStep } rest
    go options ("--menu-value-owned" : rest) = do
      require (not (menuValueOwnedOption options)) "--menu-value-owned may appear only once"
      go options { menuValueOwnedOption = True } rest
    go _ (argument : _) = ioError (userError ("Unknown option or missing value: " ++ argument ++ "\n" ++ usage))

-- | A composed image carries its unit from boot, so it takes no push, payload, relink or other observer.
validateComposedOptions :: Options -> IO ()
validateComposedOptions options = when (isJust (composedElfOption options) || isJust (composedPublicationsOption options)) $ do
  require (isJust (composedElfOption options) && isJust (composedPublicationsOption options))
    "--composed-elf and --composed-publications are required together"
  require (ramPushE2EOption options && runtimeOption options == FujiModChoice && fixedCard options && bootModeOption options == FreshBoot)
    "a composed image requires --ram-push-e2e --fujimod --fresh-boot and --cardless or --sd-card-image"
  require (pushModeOption options == RamPush && ramPayloadOption options == BankD3Choice
    && relinkModeOption options == ReviewedRelink && allowlistOverrideOption options == Nothing)
    "a composed image takes no --flash-candidate, RAM payload or relink option"
  require (wholeFixedRoute options) "a composed image runs one whole --trajectories route without other observers or packages"

-- | An SD RAM image boot or a committed NAND belongs to a fixed fresh-boot session on the FujiMod bridge.
validateSdRamImageOptions :: Options -> IO ()
validateSdRamImageOptions options = when (isJust (sdRamImageOption options) || committedNandOption options) $
  require (wholeFixedRoute options && (isJust (composedElfOption options) || pushModeOption options == NoPushBoot))
    "--sd-ram-image and --committed-nand require the fixed --composed-elf or --no-push session"

-- | Exactly one of --cardless and --sd-card-image.
fixedCard :: Options -> Bool
fixedCard options = case (cardModeOption options, virtualSDImageOption options) of
  (WithoutCard, Nothing) -> True
  (WithCard, Just _) -> True
  _ -> False

-- | A stack or reset observation belongs to a fixed session, which fresh-boots one whole route from reset.
validateStackObservationOptions :: Options -> IO ()
validateStackObservationOptions options = when (isJust (stackObservationOption options) || isJust (resetObservationOption options)) $
  require (isJust (composedElfOption options) || pushModeOption options == NoPushBoot)
    "--stack-observation and --reset-observation require a composed image or --no-push"

-- | A no-push route boots the DAT alone, so it takes no composed image, payload, relink or other observer.
validateNoPushOptions :: Options -> IO ()
validateNoPushOptions options = when (pushModeOption options == NoPushBoot) $ do
  require (ramPushE2EOption options && runtimeOption options == FujiModChoice && fixedCard options && bootModeOption options == FreshBoot)
    "--no-push requires --ram-push-e2e --fujimod --fresh-boot and --cardless or --sd-card-image"
  require (composedElfOption options == Nothing && composedPublicationsOption options == Nothing) "--no-push boots no composed image"
  require (ramPayloadOption options == BankD3Choice && relinkModeOption options == ReviewedRelink && allowlistOverrideOption options == Nothing)
    "--no-push takes no RAM payload or relink option"
  require (wholeFixedRoute options) "--no-push runs one whole --trajectories route without other observers or packages"

-- | One whole explicit --trajectories route with no segment selection, checkpoint warm-up, observer or package.
wholeFixedRoute :: Options -> Bool
wholeFixedRoute options = isJust (trajectoriesOption options) && segmentsOption options == Nothing && not (warmCheckpointOption options)
  && screenProbeOption options == Nothing && modalDiagnosticOption options == NoModalDiagnostic
  && modalLifetimeGuardOption options == NoModalLifetimeGuard && modal75ArchiveOption options == Nothing
  && modal75RetiredOption options == Nothing && prelinkedModalOption options == Nothing
  && not (menuEngineOwnedOption options) && renderOwnershipOption options == RetainedRender
  && not (menuValueOwnedOption options) && afOwnershipPlanOption options == Nothing
  && not (propertyAllocationKeeperOption options)

validateAllocationKeeperOptions :: Options -> IO ()
validateAllocationKeeperOptions options = do
  require (propertyAllocationKeeperOption options || (allocationImage4Option options == Nothing && allocationContractOption options == Nothing))
    "allocation source sidecars require --property-allocation-keeper"
  when (propertyAllocationKeeperOption options) validate
  where
   validate = do
    require (isJust (allocationImage4Option options) && isJust (allocationContractOption options))
      "property allocation keeper requires --allocation-image4 and --allocation-contract"
    require (not (ramPushE2EOption options) && not (ff80RehearsalOption options))
      "property allocation keeper is separate from RAM-push E2E and ff80 rehearsal"
    require (runtimeOption options == FujiModChoice && cardModeOption options == WithoutCard
      && virtualSDImageOption options == Nothing && bootModeOption options == FreshBoot)
      "property allocation keeper requires --cardless --fujimod --fresh-boot"
    require (relinkModeOption options == ReviewedRelink && allowlistOverrideOption options == Nothing
      && pushModeOption options == RamPush && ramPayloadOption options == BankD3Choice
      && trajectoriesOption options == Nothing && segmentsOption options == Nothing
      && null (readSymbolsOption options) && attachHoldOption options == NoAttachHold
      && not (warmCheckpointOption options) && modalDiagnosticOption options == NoModalDiagnostic
      && modalLifetimeGuardOption options == NoModalLifetimeGuard && screenProbeOption options == Nothing
      && modal75ArchiveOption options == Nothing && modal75RetiredOption options == Nothing
      && prelinkedModalOption options == Nothing && not (menuEngineOwnedOption options)
      && renderOwnershipOption options == RetainedRender && isNothing (fixedSceneFrameOption options))
      "property allocation keeper refuses publication, trajectory, checkpoint and diagnostic options"

validateModalLifetimeOptions :: Options -> IO ()
validateModalLifetimeOptions options = do
  when (afOwnershipControlOption options) $
    require (isJust (afOwnershipPlanOption options)) "--af-ownership-control requires --af-ownership-plan"
  when (isJust (afOwnershipPlanOption options)) $ do
    require (bootModeOption options == FreshBoot) "--af-ownership-plan requires --fresh-boot"
    require (modalLifetimeGuardOption options == ContinuousModalLifetimeGuard)
      "--af-ownership-plan requires the continuous installed modal lifetime guard"
    require (isJust (trajectoriesOption options) && screenProbeOption options == Nothing)
      "--af-ownership-plan requires an explicit trajectory, not a screen probe"
  when (modalLifetimeGuardOption options == ContinuousModalLifetimeGuard
    || ramPayloadOption options `elem` [BankModal75Choice, BankModalLifecycleChoice]) $ do
    require (ramPushE2EOption options && not (ff80RehearsalOption options))
      "modal lifetime guard requires --ram-push-e2e without --ff80-rehearsal"
    require (cardModeOption options == WithoutCard && virtualSDImageOption options == Nothing)
      "modal lifetime guard requires --cardless without --sd-card-image"
    require (runtimeOption options == FujiModChoice) "modal lifetime guard requires --fujimod"
    require (relinkModeOption options == UnreviewedRelink EnforceAllowlist && allowlistOverrideOption options == Nothing)
      "modal lifetime guard requires --unreviewed-relink without an allowlist override"
    require (pushModeOption options == RamPush) "modal lifetime guard cannot use --flash-candidate"
    require (ramPayloadOption options `elem` [BankD3Choice, BankModal75Choice])
      "modal lifetime guard supports only the default 223 bank or scoped 224 bank"
    require (modalDiagnosticOption options == NoModalDiagnostic) "modal lifetime guard cannot use --modal-observation"
    require (segmentsOption options == Nothing) "modal lifetime guard requires a full nonsegmented route"
    require (not (warmCheckpointOption options)) "modal lifetime guard cannot use --warm-checkpoint"
  when (isJust (modal75ArchiveOption options) || isJust (modal75RetiredOption options)) $ do
    require (isJust (modal75ArchiveOption options) && isJust (modal75RetiredOption options))
      "--modal75-owned-archive and --modal75-retired are required together"
    require (ramPayloadOption options == BankModal75Choice) "the owned modal75 archive requires --ram-push-modal-scoped"
  when (isJust (prelinkedModalOption options)) $ do
    require (isJust (modal75ArchiveOption options)) "--modal75-prelinked requires --modal75-owned-archive"
    require (ramPayloadOption options == BankModal75Choice) "--modal75-prelinked requires --ram-push-modal-scoped"
  when (menuEngineOwnedOption options) $
    require (ramPayloadOption options == BankModal75Choice && isJust (modal75ArchiveOption options))
      "--menu-engine-owned requires --ram-push-modal-scoped and --modal75-owned-archive"
  when (renderOwnershipOption options /= RetainedRender) $
    require (menuEngineOwnedOption options && isJust (modal75ArchiveOption options))
      "--render-owned and --render-frame-owned require --menu-engine-owned and --modal75-owned-archive"
  when (renderOwnershipOption options == OwnedRenderFrameStep) $
    require (isJust (prelinkedModalOption options)) "--render-frame-owned requires --modal75-prelinked"
  when (menuValueOwnedOption options) $
    require (menuEngineOwnedOption options && renderOwnershipOption options == RetainedRender && isJust (modal75ArchiveOption options))
      "--menu-value-owned requires --menu-engine-owned and --modal75-owned-archive without owned render"

-- | A regular file beneath workspace/private-data/.
privateRegularInput :: Workspace -> String -> FilePath -> IO FilePath
privateRegularInput root flag supplied = do
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root supplied)
  require (splitDirectories private `isPrefixOf` splitDirectories path) (flag ++ " must be beneath workspace/private-data/")
  status <- getFileStatus path
  require (isRegularFile status) (flag ++ " must be a regular file")
  pure path

-- | A directory beneath workspace/private-data/.
privateDirectoryInput :: Workspace -> String -> FilePath -> IO FilePath
privateDirectoryInput root flag supplied = do
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root supplied)
  require (splitDirectories private `isPrefixOf` splitDirectories path) (flag ++ " must be beneath workspace/private-data/")
  present <- doesDirectoryExist path
  require present (flag ++ " must be a directory")
  pure path

-- | The composed image bound from its bank ELF and staged publications beneath private-data/.
composedImageInput :: Workspace -> Maybe FilePath -> Maybe FilePath -> IO (Maybe ComposedImage)
composedImageInput root (Just elf) (Just publications) = do
  elfPath <- privateRegularInput root "--composed-elf" elf
  publicationsPath <- privateRegularInput root "--composed-publications" publications
  elfBytes <- B.readFile elfPath
  publicationsBytes <- B.readFile publicationsPath
  Just <$> either (ioError . userError . ("composed image: " ++)) pure (bindComposedImage elfBytes publicationsBytes)
composedImageInput _ Nothing Nothing = pure Nothing
composedImageInput _ _ _ = ioError (userError "--composed-elf and --composed-publications are required together")

-- | The owned frame step's presentation sites from the prelinked render-frame package.
renderFramePresentation :: RenderOwnership -> Maybe FilePath -> IO (Maybe PresentationSites)
renderFramePresentation OwnedRenderFrameStep (Just package) = Just <$> RamE2E.readPresentationSites package
renderFramePresentation OwnedRenderFrameStep Nothing = ioError (userError "--render-frame-owned requires --modal75-prelinked")
renderFramePresentation _ _ = pure Nothing

validateVirtualSDImage :: Workspace -> VirtualSDImage -> IO VirtualSDImage
validateVirtualSDImage root (VirtualSDImage supplied) = do
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root supplied)
  require (splitDirectories private `isPrefixOf` splitDirectories path) "--sd-card-image must be beneath workspace/private-data/"
  status <- getFileStatus path
  require (isRegularFile status) "--sd-card-image must be a regular file"
  pure (VirtualSDImage path)
validateInstalledNand :: Workspace -> InstalledNand -> IO InstalledNand
validateInstalledNand root (InstalledNand supplied) = do
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root supplied)
  require (splitDirectories private `isPrefixOf` splitDirectories path) "--installed-nand must be beneath workspace/private-data/"
  status <- getFileStatus path
  require (isRegularFile status) "--installed-nand must be a regular file"
  pure (InstalledNand path)

freshReceiptDirectory :: Workspace -> ReceiptDirectory -> IO ReceiptDirectory
freshReceiptDirectory root (ReceiptDirectory supplied) = do
  private <- canonicalizePath (resolve root "private-data")
  let path = resolve root supplied
  require (takeFileName path `notElem` ["", ".", ".."]) "--receipt-output must name a fresh directory"
  parent <- canonicalizePath (takeDirectory path)
  require (splitDirectories private `isPrefixOf` splitDirectories parent) "--receipt-output must be beneath workspace/private-data/"
  let destination = parent </> takeFileName path
  directoryExists <- doesDirectoryExist destination
  fileExists <- doesFileExist destination
  if directoryExists
    then do
      linked <- pathIsSymbolicLink destination
      entries <- listDirectory destination
      require (not linked && null entries) "--receipt-output existing directory must be empty and nonsymlink"
    else require (not fileExists) "--receipt-output must not already exist as a file"
  pure (ReceiptDirectory destination)

bindAddress :: Bind -> String
bindAddress IPv4Loopback = "127.0.0.1"

selectedPayload :: Options -> Payload
selectedPayload options = case ramPayloadOption options of
  BankD3Choice -> bankD3Payload
  BankModal75Choice | renderOwnershipOption options == OwnedRenderFrameStep -> bankModalRenderFramePayload
                    | renderOwnershipOption options == OwnedRenderSeams -> bankModalRenderPayload
                    | menuValueOwnedOption options -> bankModalValuePayload
                    | menuEngineOwnedOption options -> bankModalEnginePayload
                    | otherwise -> bankModal75Payload
  BankLifecycleChoice -> bankLifecyclePayload
  BankModalLifecycleChoice -> bankModalLifecyclePayload
  ClassicChromeChoice -> classicChromePayload
  ClassicChromeIconChoice -> classicChromeIconPayload
  ExperimentChoice (ExperimentName name) -> emulatorExperimentPayload name

launch :: Options -> IO ()
launch options = do
  arguments <- getArgs
  policy <- slotPolicyFromEnvironment
  reexecInSlot policy arguments
  root <- ViewerRuntime.workspace (workspaceOption options)
  media <- traverse (validateVirtualSDImage root) (virtualSDImageOption options)
  nand <- traverse (validateInstalledNand root) (installedNandOption options)
  receipt <- traverse (freshReceiptDirectory root) (receiptDirectoryOption options)
  let ff80 = ff80RehearsalOption options
      e2e = ramPushE2EOption options || propertyAllocationKeeperOption options
      experiment = case ramPayloadOption options of ExperimentChoice _ -> True; _ -> False
      cardless = cardModeOption options == WithoutCard || (experiment && media == Nothing)
      selectedCard = if cardless then WithoutCard else WithCard
  require (not (ff80 && e2e)) "--ff80-rehearsal and --ram-push-e2e are exclusive"
  require (e2e || not cardless) "--cardless belongs to --ram-push-e2e"
  require (runtimeOption options == RetainedChoice || ff80 || (e2e && (pushModeOption options `elem` [RamPush, NoPushBoot, FlashCandidate] || cardless)))
    "--fujimod belongs to --ram-push-e2e or --ff80-rehearsal"
  require (runDocumentOption options == Nothing || (e2e && runtimeOption options == FujiModChoice))
    "--fujimod-run-document requires --ram-push-e2e --fujimod"
  require (null (readSymbolsOption options) || (e2e && experiment)) "--read belongs to --ram-push-e2e --experiment"
  when (modalDiagnosticOption options == RetainedFilmModalDiagnostic) $ do
    require (e2e && cardless && runtimeOption options == FujiModChoice && pushModeOption options == FlashCandidate)
      "--modal-observation requires --ram-push-e2e --cardless --fujimod --flash-candidate"
    require (not (warmCheckpointOption options)) "--modal-observation runs a physical-key route, not --warm-checkpoint"
    require (trajectoriesOption options /= Nothing) "--modal-observation requires --trajectories emulation/modal75-stock-route-trajectories.json"
  when (screenProbeOption options /= Nothing) $ do
    require (e2e && cardless && runtimeOption options == FujiModChoice && pushModeOption options == FlashCandidate)
      "--menu-crawl, --ram-diff and --menu-observe require --ram-push-e2e --cardless --fujimod --flash-candidate"
    require (modalDiagnosticOption options == NoModalDiagnostic && not (warmCheckpointOption options)
      && trajectoriesOption options == Nothing && segmentsOption options == Nothing)
      "screen probes drive their own keys, not --modal-observation, --warm-checkpoint, --trajectories or --segments"
  when (ramPayloadOption options `elem` [BankModal75Choice, BankLifecycleChoice, BankModalLifecycleChoice]) $ do
    require (e2e && (cardless || (ramPayloadOption options == BankLifecycleChoice
      && trajectoriesOption options /= Nothing && media /= Nothing))
      && runtimeOption options == FujiModChoice && pushModeOption options == RamPush)
      "unqualified bank variants require FujiMod RAM push; virtual-card lifecycle needs an explicit capture trajectory"
    require (relinkModeOption options == UnreviewedRelink EnforceAllowlist && allowlistOverrideOption options == Nothing)
      "unqualified bank variants require --unreviewed-relink without an allowlist override"
  require (not experiment || allowlistOverrideOption options == Nothing) "experiments do not accept --allowlist-override"
  when ff80 $ do
    require (media == Nothing) "--ff80-rehearsal does not accept an SD-card image"
    require (nand /= Nothing) "--ff80-rehearsal requires --installed-nand"
    require (receipt /= Nothing) "--ff80-rehearsal requires --receipt-output"
  when e2e $ do
    case selectedCard of
      WithCard -> require (media /= Nothing) "--ram-push-e2e requires --sd-card-image"
      WithoutCard -> do
        require (media == Nothing) "--cardless boots without --sd-card-image"
        require (pushModeOption options == RamPush || runtimeOption options == FujiModChoice)
          "--cardless --flash-candidate requires --fujimod"
    require (nand /= Nothing) "--ram-push-e2e requires --installed-nand"
    if warmCheckpointOption options
      then do
        require (receipt == Nothing) "--warm-checkpoint writes no receipt"
        require (trajectoriesOption options == Nothing && segmentsOption options == Nothing)
          "--warm-checkpoint runs no trajectory"
      else require (receipt /= Nothing) "--ram-push-e2e requires --receipt-output"
    require (case firmwareOption options of Just _ -> True; Nothing -> False)
      "--ram-push-e2e requires --firmware"
  when (not ff80 && not e2e) $ do
    require (nand == Nothing) "--installed-nand belongs to a closed emulator rehearsal"
    require (receipt == Nothing) "--receipt-output belongs to a closed emulator rehearsal"
  when (not e2e) $ do
    require (not (warmCheckpointOption options)) "--warm-checkpoint belongs to --ram-push-e2e"
    require (trajectoriesOption options == Nothing) "--trajectories belongs to --ram-push-e2e"
    require (relinkModeOption options == ReviewedRelink) "--unreviewed-relink belongs to --ram-push-e2e"
    require (bootModeOption options == CheckpointedBoot) "--fresh-boot belongs to --ram-push-e2e"
    require (segmentsOption options == Nothing) "--segments belongs to --ram-push-e2e"
    require (pushModeOption options == RamPush) "--flash-candidate belongs to --ram-push-e2e"
    require (ramPayloadOption options == BankD3Choice) "RAM payload selections belong to --ram-push-e2e"
    require (attachHoldOption options == NoAttachHold) "--attach-hold-q belongs to --ram-push-e2e"
    require (ramCaptureOption options == NoRamCapture) "--capture-ram belongs to --ram-push-e2e"
    require (lzDiagnosticsOption options == noLzDiagnostics) "LZ diagnostics belong to --ram-push-e2e"
  require (ramCaptureOption options == NoRamCapture || runtimeOption options == FujiModChoice)
    "--capture-ram requires --fujimod"
  require (lzDiagnosticsOption options == noLzDiagnostics || runtimeOption options == FujiModChoice)
    "LZ diagnostics require --fujimod"
  require (ramPayloadOption options == BankD3Choice || pushModeOption options /= FlashCandidate)
    "RAM payload selections cannot be combined with --flash-candidate"
  require (allowlistOverrideOption options == Nothing || relinkModeOption options /= ReviewedRelink)
    "--allowlist-override belongs to --unreviewed-relink"
  -- Without `--output`, `--ram-push-e2e` restages into one fixed directory.
  let fallback = if propertyAllocationKeeperOption options
        then UniqueRuntime "xm1-property-allocation-keeper"
        else if e2e
          then ReplacedRuntime ("emulator-runtimes" </> "xm1-ram-push-e2e")
          else UniqueRuntime "xm1-viewer"
      stageFujiMod = do
        (Runtime path, source) <- ViewerRuntime.stageFujiModRuntime root (outputOption options) fallback (firmwareOption options)
        pure (path, source, fujimodRamPushBridge)
  (destination, Firmware dat, executable) <- case (ff80, runtimeOption options) of
    (True, _) -> stageFujiMod
    (False, FujiModChoice) -> stageFujiMod
    (False, RetainedChoice) -> do
      staged <- stageViewerRuntime root (outputOption options) fallback (firmwareOption options)
        (if e2e then StageStockOriginal else OmitStockOriginal)
      let Python python = stagedPython staged
      pure (stagedDirectory staged, stagedSource staged, python)
  putStrLn ("X-M1 viewer runtime: " ++ destination)
  hFlush stdout
  if ff80
    then do
      let nandPath = case nand of Just (InstalledNand path) -> path; Nothing -> error "validated NAND missing"
          receiptPath = case receipt of Just (ReceiptDirectory path) -> path; Nothing -> error "validated receipt directory missing"
      runFujiModRehearsal destination nandPath
        (resolve root "private-data/emulator-checkpoints/xm1-ram-push-fujimod-cardless") receiptPath
    else if e2e
      then do
        when (runtimeOption options == RetainedChoice) $
          callProcess executable ["tools/firmware_registry.py", "unpack", "xm1-150"]
        cardInput <- case media of
          Just (VirtualSDImage image) -> pure (CardBacked image)
          Nothing | cardless -> pure Cardless
                  | otherwise -> ioError (userError "--ram-push-e2e requires --sd-card-image")
        owned <- case (modal75ArchiveOption options, modal75RetiredOption options) of
          (Just archive, Just retired) -> do
            archivePath <- privateRegularInput root "--modal75-owned-archive" archive
            retiredPath <- privateRegularInput root "--modal75-retired" retired
            Just <$> loadModalOwnedPackage archivePath retiredPath
          _ -> pure Nothing
        prelinked <- traverse (privateDirectoryInput root "--modal75-prelinked") (prelinkedModalOption options)
        composed <- composedImageInput root (composedElfOption options) (composedPublicationsOption options)
        presentation <- maybe (renderFramePresentation (renderOwnershipOption options) prelinked) (pure . Just . composedPresentationSites) composed
        checkpointOverride <- lookupEnv "XM1_RAM_PUSH_CHECKPOINT_ROOT"
        let nandPath = case nand of Just (InstalledNand path) -> path; Nothing -> error "validated NAND missing"
            receiptPath = case receipt of Just (ReceiptDirectory path) -> path; Nothing -> error "validated receipt directory missing"
            Workspace workspacePath = root
            defaultTrajectories = case (pushModeOption options, ramPayloadOption options) of
              (RamPush, BankD3Choice) -> "emulation/ram-push-e2e-trajectories.json"
              (RamPush, BankModal75Choice) -> "emulation/modal75-stock-route-trajectories.json"
              (RamPush, BankLifecycleChoice) -> "emulation/ram-push-e2e-trajectories.json"
              (RamPush, BankModalLifecycleChoice) -> "emulation/modal75-stock-route-trajectories.json"
              (RamPush, ClassicChromeChoice) -> "emulation/ram-push-cc-e2e-trajectories.json"
              (RamPush, ClassicChromeIconChoice) -> "emulation/ram-push-cc-icon-e2e-trajectories.json"
              (RamPush, ExperimentChoice (ExperimentName name)) -> "experiments" </> name </> "trajectory.json"
              (FlashCandidate, _) -> "emulation/ui-trajectories.json"
              (ComposedBoot _, _) -> "emulation/ui-trajectories.json"
              (NoPushBoot, _) -> "emulation/ui-trajectories.json"
            checkpointRootPath = resolve root $ maybe defaultCheckpointRoot id checkpointOverride
            defaultCheckpointRoot = case (runtimeOption options, selectedCard) of
              (FujiModChoice, WithCard) -> "private-data/emulator-checkpoints/xm1-ram-push-fujimod"
              (FujiModChoice, WithoutCard) -> "private-data/emulator-checkpoints/xm1-ram-push-fujimod-cardless"
              (RetainedChoice, WithCard) -> "private-data/emulator-checkpoints/xm1-ram-push"
              (RetainedChoice, WithoutCard) -> "private-data/emulator-checkpoints/xm1-ram-push-cardless"
            runtime = case runtimeOption options of
              RetainedChoice -> RetainedRuntime
              FujiModChoice -> FujiModRuntime (FujiModBridge fujimodRamPushBridge
                (maybe fujimodRun (\(FujiModRunFile path) -> resolve root path) (runDocumentOption options))
                (resolve root "private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin"))
            relinkMode = if experiment then UnreviewedRelink EnforceAllowlist else
              case (relinkModeOption options, allowlistOverrideOption options) of
                (UnreviewedRelink _, Just reason) -> UnreviewedRelink (OverrideAllowlist reason)
                (mode, _) -> mode
            e2eSettings = E2ESettings relinkMode (bootModeOption options)
              checkpointRootPath (segmentsOption options)
              (maybe (pushModeOption options) ComposedBoot composed)
              (selectedPayload options)
              (attachHoldOption options)
              (uiConversionProfileOption options) cardInput (fixedSceneFrameOption options) Nothing runtime dat (readSymbolsOption options) (modalDiagnosticOption options)
              (modalLifetimeGuardOption options) owned prelinked
              (resolve root <$> afOwnershipPlanOption options)
              (afOwnershipControlOption options)
              presentation
              (ramCaptureOption options)
              (stackObservationOption options)
              (ResetObservation . resolve root <$> resetObservationOption options)
              (lzDiagnosticsOption options)
              (resolve root <$> sdRamImageOption options)
              (committedNandOption options)
        trajectory <- case trajectoriesOption options of
          Just (TrajectoryFile path) -> pure (Just (resolve root path))
          Nothing -> do
            let variant = dropExtension defaultTrajectories ++ ".fujimod.json"
            fujimodVariant <- (runtimeOption options == FujiModChoice &&) <$> doesFileExist (resolve root variant)
            let selected = if fujimodVariant then variant else defaultTrajectories
            present <- doesFileExist (resolve root selected)
            pure (if experiment && not present then Nothing else Just (resolve root selected))
        if propertyAllocationKeeperOption options
          then do
            image4 <- maybe (ioError (userError "allocation image4 missing"))
              (privateRegularInput root "--allocation-image4") (allocationImage4Option options)
            contract <- maybe (ioError (userError "allocation contract missing"))
              (privateRegularInput root "--allocation-contract") (allocationContractOption options)
            RamE2E.runPropertyAllocationKeeper e2eSettings executable stagedFirmwarePath nandPath image4 contract receiptPath
          else case (warmCheckpointOption options, screenProbeOption options) of
            (True, _) -> warmAttachCheckpoint e2eSettings executable stagedFirmwarePath nandPath (destination </> "warm-attach")
            (False, Just (MenuCrawlProbe path)) ->
              runMenuCrawlE2E e2eSettings executable workspacePath (resolve root path) stagedFirmwarePath nandPath receiptPath
            (False, Just (RamDiffProbe path)) ->
              runRamDiffE2E e2eSettings executable workspacePath (resolve root path) stagedFirmwarePath nandPath receiptPath
            (False, Just (MenuObserveProbe path)) ->
              runMenuObserveE2E e2eSettings executable workspacePath (resolve root path) stagedFirmwarePath nandPath receiptPath
            (False, Nothing) -> runRamPushE2E e2eSettings executable workspacePath trajectory stagedFirmwarePath nandPath receiptPath
      else do
        let Port port = portOption options
            mediaArguments = case media of
              Nothing -> []
              Just (VirtualSDImage path) -> ["--sd-card-image", path]
            conversionArguments = case uiConversionProfileOption options of
              StrictUiConversion -> []
              DeclaredUiCpuFallback -> ["--ui-conversion-profile", "declared-ui-cpu-fallback"]
        executeFile executable False
          ([ "tools/start_setup_viewer.py"
           , "--firmware", stagedFirmwarePath
           , "--firmware-name", takeFileName dat
           , "--bind", bindAddress (bindOption options)
           , "--port", show port
           , "--output", destination </> "viewer"
           ] ++ mediaArguments ++ conversionArguments
              ++ fixedSceneFrameArguments (fixedSceneFrameOption options)) Nothing

main :: IO ()
main = (getArgs >>= parseCommand >>= run) `catch` report
  where
    run Help = putStr usage
    run (Validate firmware) = validateFirmware firmware
    run (Launch options) = launch options
    report :: IOException -> IO ()
    report errorValue = hPutStrLn stderr (displayException errorValue) >> exitFailure
