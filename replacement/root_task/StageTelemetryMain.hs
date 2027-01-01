{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import qualified ArmElf as E
import Control.Monad (filterM, foldM, forM, forM_, unless, when)
import Data.Aeson (FromJSON (..), Value (Object), eitherDecodeStrict', encode, object, toJSON, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Pair)
import Data.Bits (complement, shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Either (isLeft, rights)
import Data.List (find, intercalate, isPrefixOf, isSuffixOf, nub, partition, sort, sortOn, (\\))
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isJust, listToMaybe)
import Data.Word (Word32)
import qualified Emulation.Image4Staging as I
import qualified Emulation.PlaybackOwned as Playback
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified JournalTable as Table
import Numeric (showHex)
import System.IO (hPutStrLn, stderr)
import qualified PlaybackJournal as Journal
import qualified Replacement.DisplayScanout.Artifact as Scanout
import qualified Replacement.FileService.Cold as FS
import qualified Replacement.FixedImage.ChargerRefusal as Charger
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.FixedImage.LensPolicy as Lens
import qualified Replacement.FixedImage.Record as R
import qualified Replacement.Image5Load.Artifact as Image5
import qualified Replacement.PlainLoad.Artifact as Plain
import qualified Replacement.PlainOverlay.Unit as Overlay
import qualified Replacement.PropertyService.Artifact as Property
import qualified Replacement.PropertyService.Placement as Property
import qualified Replacement.Record5Staging as Record5
import qualified Replacement.RootTask.AddressNames as Names
import qualified Replacement.RootTask.App1Controls as App1
import qualified Replacement.RootTask.Artifact as Root
import qualified Replacement.RootTask.DomainB as DomainB
import qualified Replacement.RootTask.PrimaryInterrupts as PrimaryInterrupts
import qualified Replacement.RootTask.HeldLoops as Loops
import qualified Replacement.RootTask.IdlePark as IdlePark
import qualified Replacement.RootTask.InPlace as InPlace
import qualified Replacement.RootTask.HelperCheck as Check
import qualified Replacement.RootTask.JournalPlace as JournalPlace
import qualified Replacement.RootTask.Vectors as Vectors
import qualified Replacement.RootTask.LampFrames as Lamp
import qualified Replacement.RootTask.NandGuards as Guards
import qualified Replacement.RootTask.OperationLog as OperationLog
import qualified Replacement.RootTask.PowerOffDelay as PowerOffDelay
import qualified Replacement.RootTask.RootImage as RootImage
import qualified Replacement.RootTask.SwitchOff as SwitchOff
import qualified Replacement.RootTask.RenderUpdate as RenderUpdate
import qualified Replacement.RootTask.Settings as Settings
import qualified Replacement.RootTask.KernelNumbers as KernelNumbers
import qualified Replacement.RootTask.PictureUnits as PictureUnits
import qualified Replacement.RootTask.PlaceWords as PlaceWords
import qualified Replacement.RootTask.TaskStack as TaskStack
import qualified Replacement.RootTask.UiUnits as UiUnits
import qualified Replacement.Saclac.RenderUnit as RenderUnit
import qualified Replacement.RootTask.WitnessPlacement as Placement
import Replacement.RootTask.WitnessPlacement (trapFill)
import qualified Replacement.RuntimeHelpers.Contract as Helpers
import qualified Replacement.StartupArtifact.Adapters as App
import qualified Replacement.StartupArtifact.Application as App
import qualified Replacement.StartupArtifact.Compose as App
import qualified Replacement.StartupArtifact.Contract as App
import qualified Replacement.StartupArtifact.Joins as App
import qualified Replacement.StartupArtifact.Stage as App
import qualified Replacement.StartupArtifact.Targets as App
import qualified Replacement.StartupArtifact.Types as App
import qualified Replacement.TaskStorage.Artifact as TaskStorage
import qualified Replacement.Witness.HeldLoops as HeldLoops
import System.Directory (canonicalizePath, createDirectoryIfMissing, doesDirectoryExist, doesFileExist, listDirectory)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode (ExitSuccess))
import System.FilePath (takeDirectory, takeExtension, (<.>), (</>))

data ChargerPolicy = StockCharger | RefuseCharger
data RegistrationService = Retained | OwnedAtRoot | Owned ChargerPolicy Root.LinkedAppCallback
data HeapScope = StockHeap | OwnedFixedHeap App.LinkedImage
data StartupTelemetry = WithoutReceipt | WithReceipt HeapScope
data Initializers = StockInitializers | OwnedInitializers StartupTelemetry App.LinkedImage App.LinkedImage
data ApplicationScope = StockApplication | OwnedTask1 App.LinkedImage App.LinkedImage Initializers
data LinkKind = RootTrace | RootMilestones ApplicationScope | Registration RegistrationService

entryName, recordName, outputName :: LinkKind -> String
entryName RootTrace = "xm1_root_telemetry"
entryName (RootMilestones _) = "xm1_root_task"
entryName (Registration _) = "xm1_record_root_registration"
recordName RootTrace = "XM1_TRACE"
recordName (RootMilestones _) = "XM1_ROOT_MILESTONES"
recordName (Registration _) = "XM1_ROOT_REGISTRATION"
outputName RootTrace = "root-telemetry-sd"
outputName (RootMilestones StockApplication) = "root-milestones-sd"
outputName (RootMilestones (OwnedTask1 _ _ StockInitializers)) = "root-task1-sd"
outputName (RootMilestones (OwnedTask1 _ _ (OwnedInitializers WithoutReceipt _ _))) = "root-startup-sd"
outputName (RootMilestones (OwnedTask1 _ _ (OwnedInitializers (WithReceipt StockHeap) _ _))) = "root-startup-receipt-sd"
outputName (RootMilestones (OwnedTask1 _ _ (OwnedInitializers (WithReceipt (OwnedFixedHeap _)) _ _))) = "root-startup-heap-sd"
outputName (Registration Retained) = "root-registration-sd"
outputName (Registration OwnedAtRoot) = "root-only-owned-registration-sd"
outputName (Registration (Owned StockCharger _)) = "owned-root-registration-sd"
outputName (Registration (Owned RefuseCharger _)) = "guarded-root-registration-sd"

hookSite, hookWord, stockWord :: LinkKind -> Word32
hookSite RootTrace = 0x69d160
hookSite (RootMilestones _) = hookSite RootTrace
hookSite (Registration _) = 0x69d298
hookWord RootTrace = 0xea000000
hookWord (RootMilestones _) = hookWord RootTrace
hookWord (Registration _) = 0xeb000000
stockWord RootTrace = 0xe92d4830
stockWord (RootMilestones _) = stockWord RootTrace
stockWord (Registration _) = 0xeb022061

chargerPolicy :: LinkKind -> ChargerPolicy
chargerPolicy (RootMilestones _) = RefuseCharger
chargerPolicy (Registration OwnedAtRoot) = RefuseCharger
chargerPolicy (Registration (Owned policy _)) = policy
chargerPolicy _ = StockCharger

sha :: B.ByteString -> String
sha = SHA.sha256Hex . SHA.sha256

checked :: Either String a -> IO a
checked = either H.failH pure

data BranchKind = Jump | Call

branch :: BranchKind -> Word32 -> Word32 -> Either String Word32
branch kind pc target =
  let delta = toInteger target - toInteger pc - 8
      opcode = case kind of Jump -> 0xea000000; Call -> 0xeb000000
  in if delta `mod` 4 == 0 && delta >= -0x2000000 && delta < 0x2000000
    then Right (opcode .|. (fromInteger (delta `div` 4) .&. 0xffffff))
    else Left "receipt branch cannot reach its A32 target"

receiptPublications :: (String -> IO F.Symbol) -> Word32 -> Word32 -> IO [R.Publication]
receiptPublications symbol low high = do
  command7 <- checked (branch Call 0xd985c4 0xed4acc)
  task43 <- checked (branch Call 0xd98644 0xed2b00)
  receive <- checked (branch Call 0xc23214 0xdb5124)
  let checks = [(pc, 0xe3500000, Call, "xm1_receipt_init_check" ++ show ordinal)
               | (ordinal,pc) <- zip [1 :: Int ..] [0xd985c8,0xd985ec,0xd985fc,0xd98610,0xd9861c,0xd98628,0xd98634,0xd98648,0xd98654,0xd98660,0xd9866c]]
      sites = [(0xd985a4,0xe92d4800,Jump,"xm1_receipt_init_enter")
              ,(0xd985c4,command7,Call,"xm1_receipt_init_command7")
              ,(0xd985d4,0xe3040a8c,Jump,"xm1_receipt_init_settings")
              ,(0xd98644,task43,Call,"xm1_receipt_init_task43")
              ,(0xd98684,0xe8bd8800,Jump,"xm1_receipt_init_leave")
              ,(0xc22f68,0xe320f000,Jump,"xm1_receipt_ui_enter")
              ,(0xbfb174,0xe3500000,Jump,"xm1_receipt_ui_av")
              ,(0xc22f8c,0xe320f000,Jump,"xm1_receipt_ui_controller")
              ,(0xc23214,receive,Call,"xm1_receipt_ui_issue")
              ,(0xc23218,0xe320f000,Jump,"xm1_receipt_ui_received")
              ,(0xc231e8,0xe320f000,Jump,"xm1_receipt_ui_pumped")]
  mapM (\(pc, old, kind, name) -> do
    target <- symbol name
    let addr = F.symbolAddress target
        size = F.symbolSize target
    H.ensure (addr >= low && size > 0 && size `mod` 4 == 0 && toInteger addr + toInteger size <= toInteger high)
      "startup receipt entry leaves its linked code"
    word <- checked (branch kind pc addr)
    checked (R.publication pc old word)) (checks ++ sites)

receiptEdits :: App.TargetBytes -> [(App.PieceKind, App.Span)] -> [R.Publication] -> IO [App.Edit]
receiptEdits targets carriers = mapM $ \(R.Publication component pc old new) -> do
  let target = App.Image5
      range = App.Span target (App.Guest pc) (App.Guest (pc+4))
      offset = fromIntegral (pc - App.targetBase target)
      bytes = App.targetOf targets target
  H.ensure (component == R.Image5 && App.coveredBy range (map snd carriers)
    && offset + 4 <= B.length bytes && U.word32At bytes offset == old)
    "startup receipt instruction differs from the admitted owned preimage"
  maybe (H.failH "startup receipt write differs from a word") pure (App.edit range (U.putWord32 new))

applicationStage :: LinkKind -> I.Tools -> I.ScratchDirectory -> FilePath -> B.ByteString -> B.ByteString -> FilePath
  -> [R.Publication] -> IO (B.ByteString, B.ByteString, [(Word32, B.ByteString, B.ByteString)])
applicationStage (RootMilestones (OwnedTask1 actor pump initializers)) tools scratch sourcePath _ _ result markers = do
  source <- App.loadCanonical tools scratch sourcePath
  ownedActor <- admitted (App.deriveTask1Actor source actor)
  ownedPump <- admitted (App.deriveApplicationPump source pump)
  additional <- case initializers of
    StockInitializers -> pure []
    OwnedInitializers _ init5 constructors -> sequence
      [admitted (App.deriveImage5Initializer source init5), admitted (App.deriveTaskConstructors source constructors)]
  heap <- case initializers of
    OwnedInitializers (WithReceipt (OwnedFixedHeap linked)) _ _ -> do
      piece <- admitted (App.deriveGeneralHeap source linked)
      case App.pieceFacts piece of
        App.GeneralHeapFacts facts -> do
          let (start, end) = App.heapArena facts
          H.ensure (start < end && end == Layout.imageBase) "owned heap does not end at the fixed bank"
          L.writeFile (result </> "heap-arena.json") (encode (object
            ["start" .= start, "end" .= end, "entries" .= App.heapEntries facts]) <> "\n")
          pure [piece]
        _ -> H.failH "owned heap facts missing"
    _ -> pure []
  joined <- admitted (App.compose App.registeredJoins source (ownedActor : ownedPump : additional ++ heap))
  let before = App.canonicalTargets source
      pristine = App.compositionTargets joined
      carriers = App.contractCarriers joined
      slice targets target start size =
        B.take size (B.drop (fromIntegral (start - App.targetBase target)) (App.targetOf targets target))
      image5 = (`App.targetOf` App.Image5)
      permitted target = target == App.Image5 || (target == App.Image4 && not (null additional))
  edits <- receiptEdits pristine carriers markers
  after <- admitted (App.applyTargetEdits edits pristine)
  H.ensure (all (\(target, bytes) -> permitted target || bytes == App.targetOf before target) (App.targetList after))
    "application composition modified a target outside its images"
  deltas <- mapM (\(_, App.Span target (App.Guest start) (App.Guest end)) -> do
    H.ensure (permitted target) "application carrier leaves its images"
    let bytes = fromIntegral (end - start)
    pure (start, slice before target start bytes, slice after target start bytes)) carriers
  plain <- admitted (App.plainImage (U.parsedParts (App.canonicalParsed source)))
  sites <- admitted (App.applicationSiteMap (App.compositionPieces joined))
  contract <- admitted (App.application sites carriers (App.RoleImages before plain) (App.RoleImages after plain))
  staged <- Record5.stageRecord5 tools scratch (App.canonicalDat source) (image5 before) (image5 after)
  L.writeFile (result </> "task1-application.json") (encode (App.applicationValue contract) <> "\n")
  L.writeFile (result </> "application-carriers.json") (encode
    [object ["start" .= start, "bytes" .= B.length old, "stock_sha256" .= sha old, "owned_sha256" .= sha new]
    | (start,old,new) <- deltas] <> "\n")
  pure (Record5.stagedRecord5Dat staged, App.targetOf after App.Image4, deltas)
  where admitted = either (H.failH . show) pure
applicationStage _ _ _ _ dat image4 _ _ = pure (dat, image4, [])

admitApp :: FilePath -> FilePath -> IO Root.LinkedAppCallback
admitApp bin symbols = do
  bytes <- H.readRegular 0x242c bin
  names <- H.readRegular 0x400000 symbols
  either (H.failH . show) pure (Root.deriveAppCallback bytes names)

run :: FilePath -> [String] -> IO ()
run tool arguments = do
  (stopped, status, _, errors) <- H.runBounded 120000000 1048576 tool arguments B.empty
  H.ensure (not stopped && status == ExitSuccess) (show errors)

rootPublication :: LinkKind -> Word32 -> Either String R.Publication
rootPublication kind entry =
  let site = hookSite kind
      delta = toInteger entry - toInteger site - 8
  in if delta `mod` 4 == 0 && delta >= 0 && delta < 0x2000000
    then R.publication site (stockWord kind) (hookWord kind .|. fromInteger (delta `div` 4))
    else Left "Root telemetry bank entry is not an A32 branch target"

verifyChanges :: B.ByteString -> B.ByteString -> [(Word32, B.ByteString, B.ByteString)] -> IO ()
verifyChanges stock boot changes = do
  H.ensure (B.length stock == B.length boot) "FFBOOT extent changed"
  end <- foldM check 0 (sortOn (\(start, _, _) -> start) changes)
  H.ensure (B.drop end stock == B.drop end boot) "FFBOOT suffix changed"
  where
    check cursor (startWord, before, after) = do
      let start = fromIntegral startWord
          len = B.length before
          spanAt at count = B.take count . B.drop at
      H.ensure (start >= cursor && len == B.length after && start + len <= B.length boot
        && spanAt cursor (start - cursor) stock == spanAt cursor (start - cursor) boot
        && spanAt start len stock == before && spanAt start len boot == after) "FFBOOT change differs from its admitted extent"
      pure (start + len)

atOffset :: B.ByteString -> Word32 -> Int -> B.ByteString
atOffset bytes address count = B.take count (B.drop (fromIntegral address) bytes)

composeChanges :: B.ByteString -> [(Word32, B.ByteString, B.ByteString)] -> IO B.ByteString
composeChanges parent changes = do
  let paint cursor [] = [B.drop (fromIntegral cursor) parent]
      paint cursor ((address,_,bytes):rest) =
        atOffset parent cursor (fromIntegral (address-cursor)) : bytes : paint (address+fromIntegral (B.length bytes)) rest
      candidate = B.concat (paint 0 (sortOn (\(address,_,_) -> address) changes))
  verifyChanges parent candidate changes
  pure candidate

stage :: LinkKind -> I.Tools -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stage kind tools buildImage bodyPath symbolsPath datPath image4Path = do
  work <- getEnv "XM1_RUN_WORK" >>= canonicalizePath
  result <- getEnv "XM1_RUN_RESULT" >>= canonicalizePath
  scratch <- I.validateScratchDirectory work
  sourcePath <- canonicalizePath datPath
  decoder <- canonicalizePath (I.decoderPath tools)
  dat <- H.readRegular (64 * 1024 * 1024) sourcePath
  image4 <- H.readRegular 0x300000 image4Path
  H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16") "source image4 is not canonical"
  body <- H.readRegular (fromIntegral (Layout.imageLimit - Layout.imageBase - Layout.headerBytes)) bodyPath
  symbols <- H.readRegular 0x400000 symbolsPath >>= checked . F.parseSymbols
  let symbol name = checked (F.lookupSymbol symbols name)
      address name = F.symbolAddress <$> symbol name
  entry <- address (entryName kind)
  first <- address "__fixed_body_start"
  end <- address "__fixed_body_end"
  bssFirst <- address "__fixed_bss_start"
  bssEnd <- address "__fixed_bss_end"
  record <- symbol (recordName kind)
  let recordAddress = F.symbolAddress record
      recordBytes = F.symbolSize record
  H.ensure (entry == first && recordAddress `mod` 32 == 0) "linked probe entry or record alignment differs"
  (initial, metadata, markers) <- case kind of
    RootTrace -> do
      H.ensure (recordAddress == bssFirst && recordBytes == 0x6f00 && bssEnd == bssFirst + recordBytes) "linked trace storage leaves its zero extent"
      let bytes = B.replicate (fromIntegral recordBytes) 0
      pure (bytes, ["root_entry" .= hookSite kind, "initial_trace_sha256" .= sha bytes,
        "trace_address" .= recordAddress, "trace_bytes" .= recordBytes], [])
    RootMilestones application -> do
      let bytes = B.concat (map U.putWord32 (0 : 1 : replicate 14 0))
          rootEnd = recordAddress + 64
          bodyAt addr count = B.take count (B.drop (fromIntegral (addr - first)) body)
      callback <- symbol "xm1_root_callback_witness"
      let pc = F.symbolAddress callback
          size = F.symbolSize callback
      H.ensure (recordBytes == 64 && recordAddress >= first && toInteger recordAddress + 64 <= toInteger end
        && bssFirst == end && bssEnd == end && bodyAt recordAddress 64 == bytes)
        "linked Root milestones are not the admitted Empty record"
      H.ensure (pc > first && size > 0 && toInteger pc + toInteger size <= toInteger recordAddress)
        "linked Root callback witness leaves its executable bank"
      let stockEntry = fromIntegral (hookSite kind - 0x61c400)
      H.ensure (B.take 4 body == B.take 4 (B.drop stockEntry image4))
        "linked Root save mask differs from the stock task frame"
      (receiptMetadata, publications) <- case application of
        OwnedTask1 _ _ (OwnedInitializers (WithReceipt _) _ _) -> do
          receipt <- symbol "XM1_STARTUP_RECEIPT"
          let addr = F.symbolAddress receipt
              empty = B.concat (map U.putWord32 (0 : 1 : replicate 14 0))
          H.ensure (addr > rootEnd && addr `mod` 32 == 0 && F.symbolSize receipt == 64
            && toInteger addr + 64 == toInteger end && bodyAt addr 64 == empty
            && sha (B.take (fromIntegral (rootEnd - first)) body) == "e6acccdeec0e0e4ef4f6de6aa2e99a4adb819660c5e996584708e5f022b7b2e8")
            "startup receipt is not an Empty extension of the admitted Root body"
          rows <- receiptPublications symbol rootEnd addr
          pure (["startup_receipt_address" .= addr, "startup_receipt_bytes" .= (64 :: Int)], rows)
        _ -> do
          H.ensure (rootEnd == end) "Root milestones must end an unextended bank"
          pure ([], [])
      pure (bytes, ["root_entry" .= hookSite kind, "callback_entry" .= pc, "initial_record_sha256" .= sha bytes,
        "record_address" .= recordAddress, "record_bytes" .= recordBytes] ++ receiptMetadata, publications)
    Registration _ -> do
      let bytes = B.concat (map U.putWord32 [0,1,hookSite kind,0,0,0,0,0])
      H.ensure (recordBytes == 32 && recordAddress >= first && toInteger recordAddress + 32 == toInteger end
        && bssFirst == end && bssEnd == end && B.drop (fromIntegral (recordAddress - first)) body == bytes)
        "linked registration record is not the admitted Empty record"
      target <- symbol "xm1_app_register_callback"
      let pc = F.symbolAddress target
          size = F.symbolSize target
          absent = isLeft . F.lookupSymbol symbols
      ownedEntry <- case kind of
        Registration OwnedAtRoot -> do
          H.ensure (pc > first && toInteger pc + toInteger size <= toInteger recordAddress
            && size > 0 && all absent ["xm1_app_dispatch_callback", "xm1_app_unregister_callback"])
            "linked Root registration is not confined to the fixed bank"
          pure ["owned_registration_entry" .= pc]
        _ -> do
          H.ensure (pc == 0x725424 && size == 0) "linked registration does not call the image-4 entry"
          pure []
      pure (bytes, ["call_site" .= hookSite kind, "initial_record_sha256" .= sha bytes,
        "record_address" .= recordAddress, "record_bytes" .= recordBytes] ++ ownedEntry, [])
  hook <- checked (rootPublication kind entry)
  (base, startupImage4, startupChanges) <- applicationStage kind tools scratch sourcePath dat image4 result markers
  let (appImage, appPatches, appMetadata) = case kind of
        Registration (Owned _ app) ->
          ( Root.stageAppImage4 image4 app
          , Root.appCallbackPatches app
          , ["app_callback_sha256" .= sha (Root.appCallbackBytes app)] )
        _ -> (startupImage4, [], [])
  charger <- case chargerPolicy kind of
    RefuseCharger -> checked Charger.publications
    StockCharger -> pure []
  let rows = hook : R.reservationPublications ++ charger
      newWords publications = B.concat [U.putWord32 new | R.Publication _ _ _ new <- publications]
      build = R.crc32 (B.concat (body : newWords rows : map snd appPatches ++ [new | (_,_,new) <- startupChanges]))
      appChanges = [(at, B.take (B.length new) (B.drop (fromIntegral (at - 0x61c400)) image4), new)
                   | (at, new) <- appPatches]
  patched <- checked (R.applyPublications R.Image4 (R.LoadAddress 0x61c400) rows appImage)
  bank <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) (R.Bss bssFirst bssEnd) body)
  staged <- I.candidateDat <$> I.runImage4Staging tools scratch dat base patched
  parsed <- checked (U.parseContainer staged)
  candidate <- checked (R.stageRecord bank (U.parsedParts parsed) >>= U.rebuildContainer parsed)
  let input = work </> "candidate.DAT"
      stockDir = work </> "stock"
      output = work </> outputName kind
  B.writeFile input candidate
  run buildImage [decoder, "build", sourcePath, stockDir]
  run buildImage [decoder, "build", sourcePath, "--candidate", input, output]
  stock <- H.readRegular 0x2000000 (stockDir </> "ffboot.bin")
  boot <- H.readRegular 0x2000000 (output </> "ffboot.bin")
  ffsys <- H.readRegular 4096 (output </> "ffsys.bin")
  H.ensure (sha stock == "ebf77d9e0117237ff5406a26373103d0c41072c7a53816099e069b9b53de31f7"
    && sha ffsys == "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e") "stock envelope changed"
  verifyChanges stock boot ((Layout.imageBase, B.replicate (B.length bank) 0, bank) :
    [(at, U.putWord32 old, U.putWord32 new) | R.Publication _ at old new <- rows] ++ appChanges ++ startupChanges)
  H.ensure (B.take (fromIntegral recordBytes) (B.drop (fromIntegral recordAddress) boot) == initial)
    "FFBOOT does not carry the initial telemetry record"
  chargerMetadata <- case chargerPolicy kind of
    RefuseCharger -> do
      calls <- checked (Charger.prove boot)
      let guard = newWords charger
          site = fromIntegral Charger.entry
          guardedStock = B.concat [B.take site stock, guard, B.drop (site + B.length guard) stock]
      pure ["guarded_stock_ffboot_sha256" .= sha guardedStock, "charger_callers" .= calls]
    StockCharger -> pure []
  L.writeFile (result </> outputName kind ++ ".json") (encode (object
    ([ "card_use" .= ("emulator-only" :: String), "firmware_sha256" .= sha dat, "ffboot_sha256" .= sha boot, "ffsys_sha256" .= sha ffsys
     , "body_sha256" .= sha body, "entry" .= entry, "build_id" .= build
     , "bank_base" .= Layout.imageBase, "bank_bytes" .= B.length bank, "publication_words" .= length rows
     ] ++ metadata ++ appMetadata ++ chargerMetadata)) <> "\n")

stageResidentLoaders :: App.LinkedImage -> App.LinkedImage -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageResidentLoaders (App.LinkedImage (App.ImageBytes image5) (App.SymbolBytes image5Symbols))
  (App.LinkedImage (App.ImageBytes plain) (App.SymbolBytes plainSymbols)) bootPath sysPath datPath image4Path = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  image4 <- H.readRegular 0x300000 image4Path
  image5Artifact <- admitted (Image5.deriveResidentArtifact image5 image5Symbols)
  plainArtifact <- admitted (Plain.deriveArtifact plain plainSymbols)
  _ <- admitted (Plain.canonicalSource dat image4)
  let parentDigest = "1f49314b324fa620c9dc19bfc2232efc11143b1f455c84d44fa34bad01ef8c08"
      sysDigest = "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"
      this = Image5.residentCarrier image5Artifact
      next = Plain.plainCarrier plainArtifact
      base = 0x61c400
      image5Start = 0x6a96c0
      plainStart = 0x6a9844
      markerOffset = fromIntegral (0x6a97e8 - image5Start)
      canonical address count = atOffset image4 (address-base) count
      stockImage5 = canonical image5Start (B.length this)
      parentImage5 = B.take markerOffset stockImage5 <> U.putWord32 0xe3a00000 <> B.drop (markerOffset+4) stockImage5
      parentPlain = canonical plainStart (B.length next)
      buildOffset = Layout.imageBase + 16
      priorBuild = atOffset parent buildOffset 4
      build = R.crc32 (B.concat [priorBuild, this, next])
      changes = [(image5Start,parentImage5,this),(plainStart,parentPlain,next),(buildOffset,priorBuild,U.putWord32 build)]
      producer address old new = object ["start" .= address, "bytes" .= B.length new, "stock_sha256" .= sha old, "owned_sha256" .= sha new]
  H.ensure (sha parent == parentDigest && sha sys == sysDigest && build /= U.word32At priorBuild 0)
    "resident producers require the qualified cold SD heap image"
  H.ensure (U.word32At stockImage5 markerOffset == 0xebfffdcb && U.word32At parent 0x61c008 == 1
    && atOffset parent 0x73b4ac 8 == B.concat (map U.putWord32 [0xebfdb883,0xe1a08000])
    && atOffset parent 0x73b554 8 == B.concat (map U.putWord32 [0xebfdb8ba,0xe1a08000]))
    "preloaded marker or retained producer caller differs"
  candidate <- composeChanges parent changes
  _ <- checked (Charger.prove candidate)
  writeColdStage bootPath sys candidate [("root-startup-resident-sd.json", object
    ["card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= parentDigest,
     "firmware_sha256" .= sha dat, "ffboot_sha256" .= sha candidate, "ffsys_sha256" .= sysDigest, "build_id" .= build,
     "startup_receipt_address" .= (0xaca9c0 :: Word32), "startup_receipt_bytes" .= (64 :: Int),
     "image5_sha256" .= sha (atOffset candidate 0xbf1a00 0x4f1e60), "plain_sha256" .= sha (atOffset candidate 0x1100000 0x360000),
     "producers" .= [producer image5Start parentImage5 this, producer plainStart parentPlain next]])]
  where admitted value = either (H.failH . show) pure value

stageResidentTask60 :: App.LinkedImage -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageResidentTask60 (App.LinkedImage (App.ImageBytes body) (App.SymbolBytes names)) bootPath sysPath datPath image4Path = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  image4 <- H.readRegular 0x300000 image4Path
  let parentDigest = "27897efc47bb2768ebaa8c646b1bfe556308f5ba8fc25cca1c548a3b5823af8e"
      sysDigest = "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"
      header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      bodyStart = Layout.imageBase + Layout.headerBytes
      parentEnd = Layout.imageBase + U.word32At header 8
      priorBody = atOffset parent bodyStart (fromIntegral (parentEnd-bodyStart))
      build = R.crc32 (atOffset parent (Layout.imageBase+16) 4 <> body)
      canonical address = atOffset image4 (address-0x61c400) 4
  H.ensure (sha parent == parentDigest && sha sys == sysDigest
    && sha dat == "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490"
    && sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16")
    "Task60 requires the exact qualified resident SD parent and canonical source"
  symbols <- checked (F.parseSymbols names)
  H.ensure (isLeft (F.lookupSymbol symbols "xm1_resident_wait_control")) "Task60 synthetic wait controls cannot be staged"
  let symbol name = checked (F.lookupSymbol symbols name)
      address name = F.symbolAddress <$> symbol name
      entry name = do
        target <- symbol name
        H.ensure (F.symbolAddress target >= parentEnd && F.symbolSize target > 0
          && toInteger (F.symbolAddress target) + toInteger (F.symbolSize target) <= toInteger parentEnd + toInteger (B.length body))
          "Task60 entry leaves the linked body"
        pure (F.symbolAddress target)
  start <- address "__resident_body_start"
  end <- address "__resident_body_end"
  bssStart <- address "__resident_bss_start"
  bssEnd <- address "__resident_bss_end"
  H.ensure (U.word32At header 0 == Layout.recordMagic && U.word32At header 4 == Layout.imageBase
    && U.word32At header 12 == R.crc32 priorBody && U.word32At header 20 == parentEnd && U.word32At header 24 == parentEnd
    && start == parentEnd && start == 0xacaa00 && build /= U.word32At header 16
    && toInteger end == toInteger start + toInteger (B.length body) && end <= bssStart
    && bssStart < bssEnd && bssEnd <= Layout.imageLimit
    && B.all (==0) (atOffset parent start (fromIntegral (bssEnd-start))))
    "Task60 bank extension differs from the admitted initialized and zero extents"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds bodyStart end) (R.Bss bssStart bssEnd) (priorBody <> body))
  rows <- mapM (\(pc,name) -> do
    target <- entry name
    word <- checked (branch Jump pc target)
    let old = canonical pc
    H.ensure (B.length old == 4 && old /= U.putWord32 word) "Task60 veneer lacks a changed source word"
    pure (pc,old,U.putWord32 word))
    [(0x73ac74,"xm1_loading_startup"),(0x73ac94,"xm1_loading_legacy_request"),(0x73aca4,"xm1_loading_legacy_cancel")]
  task <- entry "xm1_loading_task"
  receiptAddress <- address "__resident_boundary_receipt_start"
  receiptEnd <- address "__resident_boundary_receipt_end"
  receiptUncached <- address "xm1_resident_boundary_receipt_uncached"
  let receiptBytes = receiptEnd - receiptAddress
      indexed = not (isLeft (F.lookupSymbol symbols "XM1_RESIDENT_INDEXED_PROFILE"))
      calibration = not (isLeft (F.lookupSymbol symbols "XM1_RESIDENT_CALIBRATION_PROFILE"))
  H.ensure (receiptAddress >= bssStart && receiptAddress `mod` 32 == 0 && receiptEnd > receiptAddress
    && receiptEnd <= bssEnd
    && receiptBytes == (if calibration then 1312 else if indexed then 544 else 384)
    && receiptUncached == receiptAddress + 0x40000000)
    "Task60 transaction receipt leaves the aligned zero extent"
  candidate <- composeChanges parent ((Layout.imageBase,atOffset parent Layout.imageBase (B.length record),record):rows)
  _ <- checked (Charger.prove candidate)
  let carrier (pc,old,new) = object ["start" .= pc, "bytes" .= B.length new, "stock_sha256" .= sha old, "owned_sha256" .= sha new]
      chunks = [(pc, atOffset parent pc (B.length bytes), bytes) | offset <- [0,4096 .. B.length body-1],
        let pc = start+fromIntegral offset, let bytes = B.take 4096 (B.drop offset body)]
  writeColdStage bootPath sys candidate [("root-startup-task60-sd.json", object
    ["card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= parentDigest,
     "firmware_sha256" .= sha dat, "ffboot_sha256" .= sha candidate, "ffsys_sha256" .= sysDigest, "build_id" .= build,
     "startup_receipt_address" .= (0xaca9c0 :: Word32), "startup_receipt_bytes" .= (64 :: Int),
     "boundary_receipt_address" .= receiptAddress, "boundary_receipt_uncached" .= receiptUncached,
     "boundary_receipt_bytes" .= receiptBytes, "indexed_backend" .= indexed, "calibration_backend" .= calibration,
     "task_entry" .= task, "bss_start" .= bssStart, "bss_end" .= bssEnd, "body_sha256" .= sha body,
     "carriers" .= map carrier (chunks ++ rows)])]

data ColdCalibration = IndexedCalibration | RetainedCalibration | ResidentTransactions

data ColdStage = ColdStage B.ByteString Value

calibrationDigest :: ColdCalibration -> String
calibrationDigest IndexedCalibration = "2e91c38c786c7a3c53c774e8cd186b11f2ccc885618c776c46c6be73e9ebeb32"
calibrationDigest RetainedCalibration = "f01c276821c2134f93b885a03c28440498f4fe942ca4609ed432c369b63e324f"
calibrationDigest ResidentTransactions = "6ec67750368f7f14c92f5e0b92d856bf507bda94d1ee7419514aba5d3be3698c"

-- | The parent profile a cold media composition accepts, by FFBOOT digest.
coldMediaParent :: B.ByteString -> IO ColdCalibration
coldMediaParent parent
  | digest `elem` [calibrationDigest RetainedCalibration, calibrationDigest ResidentTransactions] = pure
    (if digest == calibrationDigest RetainedCalibration then RetainedCalibration else ResidentTransactions)
  | otherwise = H.failH "cold media requires an admitted parent FFBOOT"
  where digest = sha parent

coldSysDigest :: String
coldSysDigest = "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"

composeColdPlayback :: ColdCalibration -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> IO (ColdStage, Maybe Playback.ColdPlayReceipt)
composeColdPlayback calibration parent sys body elf = do
  let parentDigest = calibrationDigest calibration
      header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      priorBody = atOffset parent first (fromIntegral (priorEnd - first))
  H.ensure (sha parent == parentDigest && sha sys == coldSysDigest) "cold playback requires the admitted calibration FFBOOT and FFSYS"
  priorRecord <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd) priorBody)
  H.ensure (priorRecord == atOffset parent Layout.imageBase (B.length priorRecord)) "cold playback parent record differs from its CRC or bounds"
  playback <- checked (Playback.bindColdPlayback parent body elf)
  let receipt = Playback.coldPlayReceipt playback
  case calibration of
    RetainedCalibration -> H.ensure (isJust (Playback.coldTelemetry playback)) "retained cold media requires the linked JPEG trace"
    ResidentTransactions -> H.ensure (isJust (Playback.coldTelemetry playback)) "resident cold media requires the linked JPEG trace"
    IndexedCalibration -> H.ensure (not (isJust receipt)) "the compact PLAY receipt requires a cold media composition"
  let start = Playback.coldStart playback
      end = Playback.coldEnd playback
      traceBounds = maybe (end,end) (\t -> (Playback.coldTraceStart t,
        maybe (Playback.coldTraceStorageEnd t) (\r -> Playback.coldPlayReceiptStart r + fromIntegral (Playback.coldPlayReceiptBytes r)) receipt))
        (Playback.coldTelemetry playback)
      publications = Playback.coldPublications playback
      newBody = atOffset parent first (fromIntegral (start-first)) <> body
      encodePublication (site, old, new) = U.putWord32 site <> old <> new
      build = R.crc32 (U.putWord32 priorId <> body <> B.concat (map encodePublication publications))
  H.ensure (start >= priorBssEnd && snd traceBounds <= Layout.imageLimit && snd traceBounds <= fromIntegral (B.length parent)
    && build /= priorId && B.all (== 0) (atOffset parent priorEnd (fromIntegral (snd traceBounds-priorEnd))))
    "cold playback does not fit the admitted zero-backed extension"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) (uncurry R.Bss traceBounds) newBody)
  candidate <- composeChanges parent ((Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record) : publications)
  _ <- checked (Charger.prove candidate)
  H.ensure (atOffset candidate priorBss (fromIntegral (priorBssEnd - priorBss)) ==
    atOffset parent priorBss (fromIntegral (priorBssEnd - priorBss))) "cold playback changed the prior BSS bytes"
  let carrier (pc,old,new) = object ["start" .= pc, "bytes" .= B.length new, "stock_sha256" .= sha old, "owned_sha256" .= sha new]
      chunks = [(pc, atOffset parent pc (B.length bytes), bytes) | offset <- [0,4096 .. B.length body-1],
        let pc = start+fromIntegral offset, let bytes = B.take 4096 (B.drop offset body)]
  pure (ColdStage candidate (object
    (["card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= parentDigest,
      "ffboot_sha256" .= sha candidate, "ffsys_sha256" .= coldSysDigest, "build_id" .= build,
      "playback_start" .= start, "playback_end" .= end, "body_sha256" .= sha body, "elf_sha256" .= sha elf,
      "playback_trace_storage" .= (fmap (\t -> object ["base" .= Playback.coldTraceStart t, "bytes" .= Playback.coldTraceBytes t,
        "pending_word" .= Playback.coldPendingWord t]) (Playback.coldTelemetry playback)),
      "preserved_zero_storage" .= [priorBss, priorBssEnd], "publication_count" .= length publications,
      "carriers" .= map carrier (chunks ++ publications)] ++
     ["play_receipt" .= object ["base" .= Playback.coldPlayReceiptStart r, "bytes" .= Playback.coldPlayReceiptBytes r] | r <- maybe [] pure receipt])), receipt)

composeColdFileService :: FS.FileServiceCut -> Maybe Journal.StartupLayout -> Maybe Playback.ColdPlayReceipt -> B.ByteString -> B.ByteString -> B.ByteString -> IO ColdStage
composeColdFileService cut prepared playReceipt parent image4 elf = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
  H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16")
    "cold file service requires canonical stock image 4"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "cold file service parent record differs from its CRC or bounds"
  service <- checked (FS.bindColdFileService elf >>= FS.selectFileServiceCut cut)
  let FS.Span start linkedBody = FS.coldBody service
      probe = FS.coldJournalProbe service
  body <- case (probe >>= FS.journalPlanAddress, prepared) of
    (Nothing, Nothing) -> pure linkedBody
    (Just plan, Just layout) -> do
      let offset = fromIntegral (plan - start + 4)
          patch = B.concat (map U.putWord32 [Journal.startupFirstLba layout, Journal.startupCardSectors layout, Journal.startupBootCrc layout])
      pure (B.take offset linkedBody <> patch <> B.drop (offset + B.length patch) linkedBody)
    _ -> H.failH "the startup journal requires an independently prepared card prefix"
  let end = start + fromIntegral (B.length body)
      publications = [(pc, atOffset image4 (pc-0x61c400) 4, B.take 4 bytes) | FS.Span pc bytes <- FS.coldRetired service]
      build = R.crc32 (U.putWord32 priorId <> body <> B.concat [U.putWord32 pc <> bytes | (pc,_,bytes) <- publications])
      receiptFits = case (playReceipt, FS.coldFileReceipt service) of
        (Nothing, Nothing) -> True
        (Nothing, Just file) -> FS.receiptBase file >= priorBssEnd && FS.receiptBase file + FS.receiptLength file <= start
        (Just play, Just file) -> FS.receiptBase file + FS.receiptLength file == Playback.coldPlayReceiptStart play
          && Playback.coldPlayReceiptStart play + fromIntegral (Playback.coldPlayReceiptBytes play) == priorBssEnd
        (Just _, Nothing) -> False
      probeFits p = FS.journalProbeBase p >= end
        && FS.journalProbeBase p + FS.journalProbeBytes p <= Layout.imageLimit
        && B.all (== 0) (atOffset parent (FS.journalProbeBase p) (fromIntegral (FS.journalProbeBytes p)))
  H.ensure (start >= priorBssEnd && end <= Layout.imageLimit && end <= fromIntegral (B.length parent)
    && receiptFits && all probeFits probe && build /= priorId && B.all (== 0) (atOffset parent priorEnd (fromIntegral (end-priorEnd))))
    "cold file service does not fit its zero-backed extension"
  let bss = case probe of
        Nothing -> R.Bss end end
        Just p -> R.Bss (FS.journalProbeBase p) (FS.journalProbeBase p + FS.journalProbeBytes p)
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (start-first)) <> body))
  candidate <- composeChanges parent ((Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record) : publications)
  _ <- checked (Charger.prove candidate)
  let carrier (pc,old,new) = object ["start" .= pc, "bytes" .= B.length new, "stock_sha256" .= sha old, "owned_sha256" .= sha new]
      chunks = [(pc, atOffset parent pc (B.length bytes), bytes) | offset <- [0,4096 .. B.length body-1],
        let pc = start+fromIntegral offset, let bytes = B.take 4096 (B.drop offset body)]
  pure (ColdStage candidate (object
    (["card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent,
      "ffboot_sha256" .= sha candidate, "ffsys_sha256" .= coldSysDigest, "build_id" .= build,
      "service_start" .= start, "service_end" .= end, "body_sha256" .= sha body, "elf_sha256" .= sha elf,
      "retired_bytes" .= sum [B.length bytes | (_,_,bytes) <- publications],
      "retired_sections" .= length publications, "entry_count" .= length (FS.coldEntries service),
      "carriers" .= map carrier (chunks ++ publications)] ++
     ["file_receipt" .= object ["base" .= FS.receiptBase r, "bytes" .= FS.receiptLength r] | r <- maybe [] pure (FS.coldFileReceipt service)] ++
     ["journal_probe" .= object ["base" .= FS.journalProbeBase p, "bytes" .= FS.journalProbeBytes p, "receipt" .= FS.journalProbeReceipt p]
       | p <- maybe [] pure probe] ++
     ["startup_journal_layout" .= object ["first_lba" .= Journal.startupFirstLba layout,
        "card_sectors" .= Journal.startupCardSectors layout, "partition_boot_sha256" .= sha (Journal.startupBootSector layout)]
       | layout <- maybe [] pure prepared])))

-- | The parents the S2 display stage accepts: S1, S1's cold media restaged with the BOOTJ003 file
-- service, and the same with its generation-2-only control; then both with K1's timer journal fields, then with K2's
-- queue journal fields; the S4 file service whose journal restores the attach state, and the whole-root parent of
-- S1's cold media (stock file service; attach-arm control only); the restoring file service with K2's queue journal
-- fields, and its generation-2-only control; both again with K3's semaphore journal fields, then with K4's flag
-- journal fields, then with K5's helper journal fields, then with K6's own-first journal fields; the S4 file service's
-- `media_task_worker_row` control.
displayParents :: [String]
displayParents =
  [ "d971113252041db117ff2bf1a680f2ee95eeccca4eb9020ca5491427e04e05cb"
  , "c3bbe8e85b6bcd82e8f9f77ce501a55dfcaba915ac98cb504e47e1ece7654ddf"
  , "3339178d32f2e6b669a5dc2e3f36e4450661a4b10ec16021747d98074497ba18"
  , "772a417a8783b546752a1b47d24c2186fce62210bf66b3a6bb95f1886f69af2a"
  , "83ad40698840d34757fa2624dc3990468acc14d74f47760b18282ef9031d7756"
  , "20b5bf1acb7021c94e727cfe65d25a5a52501f7b9d83a18dbbf1fa34bb6991e9"
  , "eb74bc4532a6927a7a9a828b7819a003af3a687dcbed658d4ade8f5eb2fd537f"
  , "4842519d9400b39473cb59a80b08f66b60f5a17dd09fcb3a314f049b6379d69f"
  , "e8541c52a64f1f14c888196abe515bce8f7196295ee8b1cfe52b7e97c8d37d1d"
  , "e90a795970d2fd79624aafe977be435abfae010680144387c982002820b78afc"
  , "a5e3825afe7aeb64bd42c9536953b40da2280af3a7de7eef522f124584ae844d"
  , "50f3842d415ab50583cdadbde6ad5bddebb7cd303534b1e9d498956d7ac22fdc"
  , "7cf5c85375bab796815459e856067dd897a16eb7ac33ff843995f1ad55641e9f"
  , "ef3d384506e9133efad7deb50b5ebef7abba87eca2e8887f6378ffd6bda3ea7d"
  , "e511060b27b51581da32ca328acd6a86372fbfc9b410032b1b6226932f8aa48b"
  , "028dc888aab691047f4f08120d92cb61d843cbacdf0d80e3ed9579edf0bebf47"
  , "69433df34f894708a718ebe69dd08ebb7ecc0585d200ee93b4c53fce2b68c425"
  , "610866dc157cf41dbac147ac4201f4a4996ded672892c9d9dca882dd839ae214"
  , "5b011518d434b0397bf8b5f3635df997e2a98e77a2ce942a5fe4553eefb46243"
  , "f28487d95b4ef35a0926a6ef70574b92d2507e1ead3e0447c6095956d686dcbd"
  , "5476cdf4e5fde2e47ca76b36105e17f9d837b1f60212fc6167aa56d14f78ced7"
  , "f090f06bc5122830d01612ebe86df5bda986d937c6d7112e1961273c082fe07e"
  -- KD1's S1T: the row-table file service with a 53-record keep-first ring.
  , "c0e7d7301da65c3028b5e472e71f3d3b3956c3ce12f3ea9c8573c53551538483" ]

-- | The display progress words (`xm1_trace_wire::display_progress`), above the S2 display body.
displayProgress :: (Word32, Word32)
displayProgress = (0xaece00, 0x200)

-- | The owned FFBOOT, the stock-role twin (the same record without the unit's entry words) and the report.
data AppendStage = AppendStage B.ByteString B.ByteString Value

-- | Appends a linked unit's body at @start@ to the parent record, the gap from the parent body's end
-- zero-filled, and publishes @rows@ (old words checked). The record keeps the parent's BSS while the
-- body stays below it and otherwise carries an empty BSS at the body's end.
appendUnit :: B.ByteString -> Word32 -> B.ByteString -> [(Word32, B.ByteString, B.ByteString)] -> [Pair] -> IO AppendStage
appendUnit parent start body rows extra = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      end = start + fromIntegral (B.length body)
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> body <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (start >= priorEnd && start `mod` 4 == 0 && end <= Layout.imageLimit && build /= priorId
    && B.all (== 0) (atOffset parent priorEnd (fromIntegral (end - priorEnd))))
    "unit does not fit the zero-backed space above the parent body"
  H.ensure (not (null rows) && all (\(pc, old, new) -> atOffset parent pc 4 == old && B.length new == 4 && old /= new) rows)
    "unit entries are not unpublished stock words of the parent"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (priorEnd-first)) <> B.replicate (fromIntegral (start - priorEnd)) 0 <> body))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, end)] ++ [(pc, pc + 4) | (pc,_,_) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object (
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "unit_start" .= start, "unit_end" .= end
    , "body_sha256" .= sha body, "bss" .= [bssStart, bssEnd], "charger_callers" .= ownedCalls
    , "publications" .= [object ["address" .= pc, "old" .= U.word32At old 0, "new" .= U.word32At new 0] | (pc,old,new) <- rows]
    , "changed_spans" .= map span' changed ] ++ extra)))

-- | The published scanout entry words and the LCD register write's word of a linked display unit, below its
-- progress words.
composeColdDisplay :: B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> IO AppendStage
composeColdDisplay parent image4 body symbols = do
  table <- checked (F.parseSymbols symbols)
  let address name = F.symbolAddress <$> checked (F.lookupSymbol table name)
      (progressBase, progressBytes) = displayProgress
  start <- address "__display_body_start"
  end <- address "__display_body_end"
  every <- either (H.failH . show) pure (Scanout.canonicalPublications image4 symbols)
  Scanout.Publication panelPc panelOld panelNew <- either (H.failH . show) pure (Scanout.panelPublication image4 symbols)
  let published = [at | Scanout.Entry name at <- Scanout.entries, name `elem` Scanout.publishedEntries]
      publications = [row | row@(Scanout.Publication pc _ _) <- every, pc `elem` published]
  (low, high) <- either (H.failH . show) pure (Scanout.bodyBounds symbols)
  H.ensure (toInteger end == toInteger start + toInteger (B.length body) && start <= low && high <= end && end <= progressBase
    && length publications == length Scanout.publishedEntries) "display link leaves its range or lacks an entry"
  appendUnit parent start body
    ([(pc, U.putWord32 old, U.putWord32 new) | Scanout.Publication pc old new <- publications]
      ++ [(panelPc, U.putWord32 panelOld, U.putWord32 panelNew)])
    [ "symbols_sha256" .= sha symbols, "progress" .= object ["base" .= progressBase, "bytes" .= progressBytes]
    , "contract" .= Scanout.contractValue publications (low, high) (sha symbols) ]

-- | The FIFO-control guard over `orr r3, r3, r1` at 0x64c5e0, its zero-filled stacks inside the body.
composeColdGuard :: B.ByteString -> B.ByteString -> B.ByteString -> IO AppendStage
composeColdGuard parent code symbols = do
  table <- checked (F.parseSymbols symbols)
  let address name = F.symbolAddress <$> checked (F.lookupSymbol table name)
      (progressBase, progressBytes) = displayProgress
  start <- address "__guard_body_start"
  end <- address "__guard_body_end"
  entry <- address "xm1_c1_guard_fifo_control"
  trace <- address "XM1_TRACE"
  word <- checked (branch Jump 0x64c5e0 entry)
  H.ensure (start >= progressBase + progressBytes && toInteger start + toInteger (B.length code) <= toInteger end
    && entry >= start && entry < end && trace == 0xad9000) "guard link leaves its range or its trace instance"
  let body = code <> B.replicate (fromIntegral end - fromIntegral start - B.length code) 0
  appendUnit parent start body [(0x64c5e0, U.putWord32 0xe1833001, U.putWord32 word)]
    ["symbols_sha256" .= sha symbols, "guard_entry" .= entry, "trace_instance" .= trace]

-- | The render unit: the frame step, menu engine, modal dispatcher and presenters, above the display storage,
-- and its 23 rows. Its BSS stays zero-backed above the body.
composeColdRender :: B.ByteString -> B.ByteString -> B.ByteString -> IO AppendStage
composeColdRender parent body symbols = do
  table <- checked (F.parseSymbols symbols)
  let address name = F.symbolAddress <$> checked (F.lookupSymbol table name)
      symbol name = either (Left . show) (Right . F.symbolAddress) (F.lookupSymbol table name)
  start <- address "__render_body_start"
  end <- address "__render_body_end"
  bssEnd <- address "__render_bss_end"
  H.ensure (start >= renderBase && toInteger end == toInteger start + toInteger (B.length body) && end <= bssEnd
    && bssEnd <= Layout.imageLimit && B.all (== 0) (atOffset parent end (fromIntegral (bssEnd - end))))
    "render link leaves its range or its BSS is not zero-backed"
  publications <- either H.failH pure (RenderUnit.unitPublications (Just . U.word32At parent . fromIntegral) symbol)
  appendUnit parent start body [(pc, U.putWord32 old, U.putWord32 new) | R.Publication _ pc old new <- publications]
    ["symbols_sha256" .= sha symbols, "render_bss" .= [end, bssEnd], "rows" .= length publications]

-- | The render link base, above `xm1_trace_wire::display_storage`.
renderBase :: Word32
renderBase = 0xaf2600

stageAppend :: String -> [String] -> Int -> (B.ByteString -> B.ByteString -> B.ByteString -> IO AppendStage)
  -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageAppend reportName parents limitBody compose bootPath sysPath bodyPath symbolsPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  body <- H.readRegular limitBody bodyPath
  symbols <- H.readRegular 0x400000 symbolsPath
  H.ensure (sha parent `elem` parents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- compose parent body symbols
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [(reportName, report)]

-- | The S2 display images the guard stage accepts: owned and stock-role twin on the BOOTJ003 parent, and the same
-- on its `media_task_worker_row` control.
guardParents :: [String]
guardParents =
  [ "c4cf4b6d60df174f520aa6c54bc48ee85df826dc00282855101152d3b85968a9"
  , "45830502607c8d26b6d3837d2688a302aa137b0dae0fef39d3344f765322aabb"
  , "7932090d0a1a06f807a9bd1a95d03f976cc61223259b0e7f1f1df14a7f5328bd"
  , "96a82a77bb0bcfd347ffd4af0e5037b7ad58733dc35ba641a1cbf55129624b74"
  , "72ba9338333a48855902cb521758763d5208e7edc05d799fe2bdaa4bac1cca14"
  , "a53cae132ccb703c8126c584f34c77a7f187b4a11bed8a641b39d9c4c8e0005b"
  , "03c696ce6afd623a7337c5d274806e7120d6ab1c17d1c45033c94e300f4436a5"
  , "b0f6f89ff60a7c315bb1fc64a42a4ad4c64b2d51808a0753d93bc4a2e23a9690"
  , "630dd336f9a85ccd6ebb166220e7ac02c40636263ce335d4e1513de8fb776042"
  , "0d968ce8c07c2fd3b0467d213ae9f2f01ac295c8e0c01415c5e68ef6f40bfe15"
  , "344d2e7e1af45e2ec87803bac7a6e8b265c794ad435ab381a8c7e64b59052228"
  , "c265c8237bd6ae738abe3a9d32ac124b656f21f0af3df5e3fc4b245242efa04e"
  , "18a3eaa7cfc1a84ae0f5eab25668b487e8bd29164beaf8606be55aeb0428871c"
  , "ccfc9f7d07ede56f8b127f4a4d773ffae7434a2e0f645733e667455f8eb4588f"
  , "2cbfe90007558b2d44adc0d2cf41c97c285263acced11597dd4a56336c488aba"
  , "3711df90e4cbc2c59f49ce7441311053a8ced036ceabe25d88715de0df4be2a5"
  , "0f71a33488103dc6ad3cbd283ee91ed01f61f2ea27143da208c40a3e8c831804"
  , "cfd825b17fa6c486c9131727d11c759ea54a3f74b34d8719d71e544e2352363b"
  , "d3fd4757b27eca6ecf7c02ae2b07124a34d91e89cae630c111c6d55db9811e3f"
  , "cc5eff532f13b29552e0a32f734e3369dfd9284beb0516199c8cc8dc9416b5f6"
  , "cad609ea9a22c32ff38d7074e0e66f4e8454ea317cfec6eb9e03916c2fe157d9"
  , "d467f3323d2e9ae9acd5ea73bd101278d3b07e700f09bcc87aa3d1c60d5f8112"
  , "2ffbe161b51843f3a5e9404a44c7864975a4b4b55e7757c95d6bc01eea27bff2"
  , "e7cfa9064683214e52a8fff61ee45d88facc49b077ed8716e30ee91b73e13212"
  -- KD1: owned and stock-role twin.
  , "1ace7e706c39945042b63e8f1be835b9651c032c20d021427874b56f9ad80598"
  , "ceee20f58dda7fa0cc3e46209ef959e679086f13a881a5db988e0df39ec9fa50" ]

-- | The S2b images the render stage accepts: owned and full stock twin, and the same on the `media_task_worker_row`
-- control.
renderParents :: [String]
renderParents =
  [ "0df6146b80779a891198fd5c4116a5ade0bdb079cf70d6747ec524212a008a58"
  , "8cfc968b0e9240068e0ad3109cc7b9a5e5bb2a8538b779d2764d2e5e2e1690c8"
  , "f5f56e854cd1c75e41e0d79243a79015a0f876f2be2b62be62d37c146b46e4e4"
  , "691433b13fa6733a2da4c76f87ca7f71aa92ce90a26823d129c42377d9d4e2d0"
  , "e99e3e262a2394e1d48ccdd9119d72fb9513cb9b1b2cff06cd1dbf14deab1251"
  , "37d1760d73ad1bc04438edafa866fa1cba1876c8f4ea042bc8cf59ea274346ba"
  , "7a3216f3d30d718c36caaa1980ad91dcedc69cf6de6d864fb7f44c95ec615aeb"
  , "72c5ef7e210f34099f23199bd2650f3862e97cc46fb45801a302f17d379b938c"
  , "8accd1fdbebe7f4aba2d22fc72f335fcb0b6c9a920fa73d71ae22e28fdc73f95"
  , "492197763d5aa4cad68902f491de9d949cedb4e1d642a5fdd2797c876471cac8"
  , "579ff53e18e17cae78eeb9638d23a30fb449ca40cfd1a9d8dbf967d2719517ab"
  , "bb9717765090ccf684a7eb6734534ebcea7c26d6a0ac6fb80e2b0851a839d2d7"
  , "e3d9b2a2aedddb1f3208dd87913b94d249c47645b9fbe5a54455c9e941b30b8a"
  , "98ecb992ed9a83ce85d2913df70257c4e1df97c3a84978d291421959864b3ef3"
  , "1332f98ba46a388a16857262eb36a754d2cc3d7e2245d598e703c561a3af557c"
  , "93b7bab44ba69efb3e771657b9b1011c6cecdc4d8466f87b8845df89e3e59f31"
  , "7e11de3ebfad8e250c655ad8f72e239d62d499192da2a8529f0369b61d39f396"
  , "d4a20ddc69e90f63164c56c4fa85c260eecf4fcc8bbaf11aea1353a85243318d"
  , "e84d381aa0fc81ce8ac0c110cbe6638de0b4afd08f14f837eda664290da5001b"
  , "36a05a5510221142c40867667570fe64e19efd55c8b55f8bf192287bfce0086b"
  , "c79df0856e6bd2ab2606b39c7172cf13e42cf0e8ee9e7f3cd04789aceb896ebc"
  , "2dd87b87fea114b024421cffdff96c9437ad95f78977455ea5f65450a77ba612"
  , "169bd0fb906ac8d5d68f0a92b2f96215c2561c9b84ff321e67f9c93ea761e353"
  , "d84480fd66ffbd9d180e4b8873e4ca9dc05a5f456dd22ec0852cd6fa7dbfc05c"
  , "aa686847a485d8715a3238635d89b2e016249fdaafd8224839833c1703616518"
  , "b7d6dce23110c692e4b52130e7ac20ab28a7a6e9196c5ff0889b78f28441fc5c"
  , "f0c934912b0c528cfcf60bfa34eea6144cb4592005b1ed3d61901e50d2ce147e"
  , "c30c78a4a19b42bd97499246d7063a96eb5d24ee4a89fb7d365570fc1a6ab6cd"
  , "41b951feb15f1cec338acc0f8c80461c0fec40f3d7a22dfa83f03bc700b114a7"
  , "d1047abbf57a4a8357ac689efa71e506f439e7f58f53c4e7254a672eddbc0ab8"
  , "aafd67e71a5c88eaf1ff79f0631919d3451a5c54cc0e8e1777cb364d6212e874"
  , "b74d08ef6293e045d916247013a7c7bd87146e672ac959a563c6b14b1ff546dd"
  -- KD1: owned and full stock twin.
  , "15a0d019fc10026a99cbc65af165f07517b69b8f8b9994ffa9ae8bd90a385f5a"
  , "4b3421a7982a22ab5015e0707e3d3eba436a15dec8c38923251b7f81f15e9796" ]

-- | The S3 and S4 render images the timer stage accepts: owned and full stock twin.
timerParents :: [String]
timerParents =
  [ "cfc87c14125a0f9a04cb641b34db2957aad5ba3aa9faf4d5fa993c53d04067f7"
  , "888ad59fa2932aad936421bcabd3f79815d0ae44e9d6a5480d3c29d32a0bc7b0"
  , "c1904cba3f794f4f3beddaf993f7bc62402422d1fd6b9e46aba7c01be7ffb5a4"
  , "dc286ac68a9c3f86623168c2049baaef8f9e5447abd3ca6b639cdb9a7ffaec34"
  , "d124fe6542bd355f9843f4f51e7e4bea1d74a6780b175c9424aeca9b3eca3cb5"
  , "fd1ff111f1b1af36150482dae0217260d071d3dfa69cbc5e5f057bd35d76b3c9"
  , "f8e2f27b7a073ee05db4b3ce43ed78106dd6e2048248dcbc80159f3b12da12ad"
  , "24f4b2d0d7e95cc852e3623282957c6896fc1d0d3c8aa882156b5fe11ac5a225"
  , "925e9be57a1b12c78fbf8006bf3832a81230b6e08b2f528f2ab71202870ea3e3"
  , "e7c7462fb095e10685067f6b0c4a2a48147321e562e02e887507f489e9de464d"
  , "9f048227301f144c0d2971f1f5bbfd602e67309e26abb0fddbc24be2939f050a"
  , "8ddcbffbc6766f12e003ed179ca7f01407583cc66dc35e7a798898896e0d89bc"
  , "13534b9a72f8f06a83aaff680b5a5290c68bb767cab34a4bda273f414517bc5d"
  , "6fccc56d8ad7f5e7ee43e04f6a8c4a924e7ad5ab9b266a0356f24e5da4a0705d"
  , "060967cc12e8419889879c90d7524665d3b35ed32dd05ee0c5fde469550c777d"
  , "f7fd295ef97f0dcff38841408862a5d07067283909f239db9c3cedc2d638f965"
  -- KD1: owned and full stock twin.
  , "55b81bf5422fa07180899ee2482fc281b23e333e1d7408377a7a7f6bc5433c10"
  , "84520d1805722cc41e3841a7083cad077fbb9188a847fa67f42caa5093705d54" ]

-- | The stock timer extents, A then B, with the digest of their bytes in the pinned 1.50 loaders.
timerExtents :: [(Word32, Int, String)]
timerExtents =
  [ (0x44a50, 0x4dc, "38c8a073a92f098b5addbd6588da422ce8ab77ed09817e721e20854129d3cf6c")
  , (0xd4a10, 0x4dc, "f501ed7fd108fce78fc318d52aeab67f93f05e84fedce95d4db832bb39364644") ]

-- | K1: the owned timer over both stock timer extents and the task-storage guard over its image-4 window, with a
-- new build id in the record header. The twin carries the record change alone.
composeColdTimer :: B.ByteString -> B.ByteString -> [B.ByteString] -> B.ByteString -> B.ByteString -> IO AppendStage
composeColdTimer parent image4 timers guard guardSymbols = do
  H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16") "the timer stage requires canonical stock image 4"
  artifact <- checked (TaskStorage.deriveArtifact guard guardSymbols)
  let (guardStart, window) = TaskStorage.windowBytes artifact
      guardStock = B.take (B.length window) (B.drop (fromIntegral (guardStart - 0x61c400)) image4)
      extents = zip timerExtents timers
  H.ensure (length timers == length timerExtents && all (\((start, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent start bytes) == digest && owned /= atOffset parent start bytes) extents)
    "a timer extent is not the stock loader's or its linked image differs in length"
  H.ensure (atOffset parent guardStart (B.length window) == guardStock && window /= guardStock)
    "the task-storage window differs from canonical image 4"
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      rows = [(start, atOffset parent start bytes, owned) | ((start, bytes, _), owned) <- extents] ++ [(guardStart, guardStock, window)]
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      body = atOffset parent first (fromIntegral (priorEnd - first))
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd) body)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior) && build /= priorId) "parent record differs from its CRC or bounds"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd) body)
  let recordChange = (Layout.imageBase, prior, record)
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = (Layout.imageBase, Layout.imageBase + Layout.headerBytes) : [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "timer" .= [object ["start" .= start, "end" .= (start + fromIntegral bytes), "owned_sha256" .= sha owned']
                 | ((start, bytes, _), owned') <- extents]
    , "task_storage" .= object ["start" .= guardStart, "end" .= (guardStart + fromIntegral (B.length window))
        , "linked_sha256" .= sha guard, "symbols_sha256" .= sha guardSymbols]
    , "changed_spans" .= map span' changed ]))

stageColdTimer :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdTimer bootPath sysPath image4Path timerAPath timerBPath guardPath guardSymbolsPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  image4 <- H.readRegular 0x300000 image4Path
  timers <- mapM (H.readRegular 0x4dc) [timerAPath, timerBPath]
  guard <- H.readRegular 0xe4 guardPath
  guardSymbols <- H.readRegular 0x10000 guardSymbolsPath
  H.ensure (sha parent `elem` timerParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdTimer parent image4 timers guard guardSymbols
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-timer-sd.json", report)]

-- | The K1 images the queue stage accepts: owned and full stock twin, then the same over S4 with K1's capacity
-- control.
queueParents :: [String]
queueParents =
  [ "f5d5f5a9e058a44774318d8bf432f873c5758440c40a087c72b501b86a76ce9d"
  , "a769a5bd20c8febd12a4b1ec36d6180422502e591b3f8290f9003ee67e61d87b"
  , "a399931c524ff9004bef4f2c977f8f5ce3803ba3fe2a06fc777a167492104c52"
  , "0907d1ab2cc4031a7387184898419c4ec590336afcd77e1f8e85ebe433fdc3ad"
  , "5c9e170d122591e2d30a950ef013481fecde2c99e9a43eaf3af2ebf13d94b285"
  , "b01f7e9bd790f27cb9129b9e598348f7e5655558e34cf062bd871c3ee51d2a4f"
  , "86beda4ba63770a55e571b5bd7c6931ec7a3a99628da1bd989b28dec6e0c70f8"
  , "312744f30fd2249a895d047d5df1906212893f8a150d839817bf8c56c4bc1aec"
  , "195e1040f7711e5aaf92fcede623691737f78d3afdab9a2645b4e75ac9eac28d"
  , "d1dadb17d55e9ba63c0f5dc55d2077a2d5b04eb78caeab8508e530d689c80cb5"
  , "16a7d9fe34746ba1cc2440fc3f6fb2975a9602fb7038dba2d64fe187ceb6d36c"
  , "2cc61d70831272f680390ec08e27767e9615a9c1daa4dca290437547c3091701"
  , "c078eb71b65ecffd0d3f042059f23537d3d5de0d0612ba29e6ef75fbfc003fdf"
  , "86a275daf8bf8ee08236ee6260f23d7a89cf7a36bc6bf483944ee336d259fabc"
  , "d29c8d64847c278c2d6b3e44879569a9bd47561a4517bde476323ec9b366e099"
  , "f0588490158f2ffc3cd189cc470ebc95c313ea688f257ec8b5f1b08fdbae552b"
  , "40fc0e8efa46ef29ff55a3bdc6244cdd398a83e10619c065c14a8b420e65d8a3"
  , "539df7815fcd63440c3cd9e94c875c3d14f31910c78f67ba5b8b3233ebb18810"
  , "38ee7dd489d2550114d47b1cd91af80cacca87857fa99f831fd20af0076c6f87"
  , "dd67a506287d2fbc14b8baa459258680b8eb9db7f2a29e39b21f59b5f4e2f2d9"
  , "e17f27c098a14131da7d25eb9e7c2e83a29463dc5eacb119c6cbf2169e88982f"
  -- KD1: owned and full stock twin.
  , "1190092c3dd97dee075ad45c18019051ce54fb8ee93b23fcdee02b0b629426b9"
  , "cb851f46e9a135e8530122aef4a1d1320544a6d61222a32277215e5f7468738c" ]

-- | The loader-A stock runs K2 replaces, with the digest of their bytes in the pinned 1.50 loader. Loader B
-- stays stock.
queueRuns :: [(String, Word32, Int, String)]
queueRuns =
  [ ("ring", 0x48edc, 0x1ae0, "65e7d982346664d0de74ab8171ebea93db216d81bc626c632b7f0a354d05fc1f")
  , ("dq-objects", 0x4d49c, 0x120, "585d21e66ef1e35b0dd18b45156e063202de9f737b3ed9ede5d76ab21011187c")
  , ("unchecked", 0x411cc, 0xf0, "36e17eae8351a054bde8828ba27c07dfea8979a4f51548f4d6b553cc6dfa6adc")
  , ("blocks", 0x4b41c, 0x930, "f367facc81815e1d74dc86e95b66ed1475ff8c6e8b2b657bd4f95424e9d1cd6b")
  , ("fp-objects", 0x4d6c4, 0x154, "6dca7d85a13f09133e04f0383f7ec293a00e3f2e0e2c0b70ffb4d06d98ce3022") ]

-- | The K2 domain-A bank body's link base, above the render unit's BSS, and the `xm1_trace_wire::queue_progress`
-- page with its staged magic.
queueBankStart, queuePage, queuePageMagic, queuePageBytes :: Word32
queueBankStart = 0xb10c00
queuePage = 0xb18000
queuePageMagic = 0x31475051
queuePageBytes = 0x810

-- | K2: loader A's owned data queues and fixed pools over its stock runs, their bodies appended to the record at
-- `queueBankStart`, and the counter page's magic. The twin carries the record change alone.
composeColdQueues :: B.ByteString -> [B.ByteString] -> B.ByteString -> IO AppendStage
composeColdQueues parent runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = queueBankStart
      end = start + fromIntegral (B.length bank)
      extents = zip queueRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (length runs == length queueRuns && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    "a queue run is not the stock loader's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (start >= priorEnd && end <= queuePage && build /= priorId && not (B.null bank)
    && B.all (== 0) (atOffset parent priorEnd (fromIntegral (end - priorEnd)))
    && B.all (== 0) (atOffset parent queuePage (fromIntegral queuePageBytes)))
    "the queue bank body or its counter page is not zero-backed above the parent body"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (priorEnd-first)) <> B.replicate (fromIntegral (start - priorEnd)) 0 <> bank))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (queuePage, atOffset parent queuePage 4, U.putWord32 queuePageMagic)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, end), (queuePage, queuePage + 4)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= queuePage, "bytes" .= queuePageBytes, "magic" .= queuePageMagic]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `queueRuns` entry and `PREFIX-bank.bin`.
stageColdQueues :: FilePath -> FilePath -> FilePath -> IO ()
stageColdQueues bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) queueRuns
  bank <- H.readRegular (fromIntegral (queuePage - queueBankStart)) (prefix ++ "-bank.bin")
  H.ensure (sha parent `elem` queueParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdQueues parent runs bank
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-queues-sd.json", report)]

-- | The KS images the semaphore stage accepts, each lineage with K3's, K4's, K5's and then K6's journal fields: owned and
-- full stock twin, then the queue-full, pool-refusal and K1 capacity controls.
semaphoreParents :: [String]
semaphoreParents =
  [ "01eab3188f24035d27b301f48f278615c60507836b0d1870462735a8e4cb2836"
  , "c248601edbe046bf915b1f6a357dac5dc6715eef517850c256c09d97abc87e88"
  , "7fa1fbce468fb73f828a242042452f1fad84dcd6e87f91113f4448a9cc5c10ed"
  , "eaa4cc9534f0e869cb6e902eccecd1c1d4b9804f4a5f21e7e38150e631e9e79b"
  , "cca1c03ca1d48bb3a56e852f39e8cbc27bb9111ef1b6eab8d745957f8555eb47"
  , "2795fbeb3effe0f54f98e87c46643a311e50c98acfb906dc8f37330cdda40e4b"
  , "49bdb6c40baf1ef5193890fe3306f372b87d047a3c29b63ce8426fa5d6852931"
  , "4007fa3f2a7fcce21fcfe906e0deabf7db5f8fd8b746bd07e3269a15c628a0a6"
  , "d34248b39f731a067954944763a786b7bf24ee4ac33c4b15886207831940654d"
  , "d7b6390a88c2e76db3961ed278023c00c9d59915bcbe03e98b7c335df0a8d30a"
  , "294a2785afb2a80919127291471cfd54918f07c537d46b89feb8c4d5b8a4754f"
  , "69dcf506262f9df34841d1fcd5cef77a9ae7bd7f0c541533ffd97ac48059ec43"
  , "741329dacd9d823795fd68c6d391aada077913ccbc79e6c54f5783280b001e6f"
  , "b89ac40272f8a5bdf954edde2e179d2446dcf294f0468423d2561bf4f9daf898"
  , "cac0feec84f5765aaa6ea99508fceaa261321778ee7e77c829d827d32b78c619"
  , "74206f1922f06c56bdbd335f248bf2532a83ef5edecfe291101eda01d8fca0b9"
  , "94ba6b39cb84f4351d2cce20d93e0f15aeaaa79245af334d5031e2c9105ba15e"
  , "09bdcc09ec478d4a9616eee8ba2c9174153fb51e3c7aac20f8f051cd38be477b"
  , "6e5b4505f11e53b663e266f187e99a95235f4733addcae293b89743d03d2a09e"
  , "c871eefb7165e92672ec60b8ae390dc67c7fc0a44f7ba950f6464601861b8beb"
  , "129b0a4f0b0ea7016d917d189a3576d0340514af3b9afadb2cea1f2997eb8da0"
  , "3cd8539930c85448c5df8b57156a509b1324c5f94bb3138d559e704bbb841d5a"
  , "5db29305045ab1ef905aa79fb6c9f8a57fd04499f842adbcdd5306a1800f5916"
  , "c66611244278b0aaa4b902af4eb590c2d668b4bc8e50b0f671db0791eefe584a"
  , "e806f235593abb32b04c1ebfe4c6cb3a8ec044e95a560dc2e83e92996a02d930"
  -- KD1: owned and full stock twin.
  , "dbf0f088485016fc6b097a47e34242e1f5086ecf911e939d3a2c5173a89647de"
  , "1bb3b5ea1d357d2d93707be76f928175f9865d31fa21070a3c8f1fe803aa9778" ]

-- | The loader-A stock runs K3 replaces, with the digest of their bytes in the pinned 1.50 loader. Loader B
-- stays stock.
semaphoreRuns :: [(String, Word32, Int, String)]
semaphoreRuns =
  [ ("service", 0x47604, 0xa40, "241905b43707909a03d1d96a800511f452e53862b90e1aa305ade606ade26a16")
  , ("config", 0x4d2a8, 0xf4, "16496ef82e11aeadb1865745eaa8060f60863c105defdc458573e5886ecf652d") ]

-- | The K3 domain-A bank body's link base, above K2's queue page, and the
-- `xm1_trace_wire::semaphore_progress` page with its staged magic.
semaphoreBankStart, semaphorePage, semaphorePageMagic, semaphorePageBytes :: Word32
semaphoreBankStart = 0xb19000
semaphorePage = 0xb1a000
semaphorePageMagic = 0x31475053
semaphorePageBytes = 0x920

-- | K3: loader A's owned semaphores over their stock runs, their bodies appended to the record at
-- `semaphoreBankStart`, and the counter page's magic. The record body takes the parent's bytes up to the bank,
-- K2's queue page among them. The twin carries the record change alone.
composeColdSemaphores :: B.ByteString -> [B.ByteString] -> B.ByteString -> IO AppendStage
composeColdSemaphores parent runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = semaphoreBankStart
      end = start + fromIntegral (B.length bank)
      extents = zip semaphoreRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      gap = atOffset parent priorEnd (fromIntegral (start - priorEnd))
      queueMagicAt = fromIntegral (queuePage - priorEnd)
  H.ensure (length runs == length semaphoreRuns && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    "a semaphore run is not the stock loader's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= queuePage && queuePage + queuePageBytes <= start && end <= semaphorePage
    && build /= priorId && not (B.null bank)
    && B.all (== 0) (B.take queueMagicAt gap) && B.all (== 0) (B.drop (queueMagicAt + 4) gap)
    && B.all (== 0) (atOffset parent start (fromIntegral (semaphorePage + semaphorePageBytes - start))))
    "the semaphore bank body or its counter page is not zero-backed above the parent body and K2's queue page"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (start-first)) <> bank))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (semaphorePage, atOffset parent semaphorePage 4, U.putWord32 semaphorePageMagic)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, end), (semaphorePage, semaphorePage + 4)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= semaphorePage, "bytes" .= semaphorePageBytes, "magic" .= semaphorePageMagic]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `semaphoreRuns` entry and `PREFIX-bank.bin`.
stageColdSemaphores :: FilePath -> FilePath -> FilePath -> IO ()
stageColdSemaphores bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) semaphoreRuns
  bank <- H.readRegular (fromIntegral (semaphorePage - semaphoreBankStart)) (prefix ++ "-bank.bin")
  H.ensure (sha parent `elem` semaphoreParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdSemaphores parent runs bank
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-semaphores-sd.json", report)]

-- | The K3 images the flag stage accepts, with K4's, K5's and then K6's journal fields: owned and full stock twin, then
-- K3's queue-full, pool-refusal, K1 capacity, signal-loss, bus-lock timeout, handler-signal and C1 delete controls.
flagParents :: [String]
flagParents =
  [ "a0f84f54181f110385638af0b0e14f06778a6847fdceff6aed17a9affdcfcae3"
  , "ee015f358cd0676ddef2e848f4474349556835134ce323414374916082c25cc4"
  , "c858d509e83f6876daef6e88cad68a9a562bebe49517fa12f3858ec2eff8f0d4"
  , "6cb075bcc313f175cf84c8fb821fa2893590edc4626b20b9fa380d5447ea1c9b"
  , "7c68adcde657ee2a892f7a8b4549034ff641459f18678427c670cb843f6237e1"
  , "fccadb51eafd48d8d9ffb03df0c3ed917fe31690d330186dad015baaa09d2446"
  , "4314790be4410f72822d298e1781560d66938e294b617569b443c5c5ddca2dae"
  , "75bc5cece871fcf73896c270f74e8850f17a34cb612c663da35b70d6f7722ca0"
  , "822469f31c67bebe6dc33460cec611c14bb87649ddffe07edee6fba73a348413"
  , "37b2c4ce7cb0eb7530b1e19c182b169ea37d624f812b85b20fa0f2902655d79f"
  , "125ceb0fe0964dddbbce332b572d1f6cbabd7f859af47bb3ed0323d676a119dc"
  , "d1ddfc051a97c6ca2de390308427e9acfee31952c08d9601f7028fa14a376ca9"
  , "82c40ad5a93f0eda526aad9d816d904ce7cde020185a4f1a268d22d00f2c9c41"
  , "d591aff7f280f27625a4403132c94ec1232c82ce50b6ef46634718abd49f4e58"
  , "d41950f1b71ce9b2cc4ae7f960c71cfe9a4de67dad575e7490e367c64dbeda06"
  , "f1afeb252f61ad30c546198ad69337881b29623e62deeba35f7c57676f37a0b3"
  , "1b1dbb98c1b342ac312516efa32d982e0ca04420a036ca3862f86ec40fb00205"
  , "b447720a51344bb7c1e7bea5d157d6ef55ea7f360dccc6670b8248d9af38f992"
  , "8c0f47c9a00175f4b7c690e46e6086babe4d065ea2ee651d861296a6aefd75d5"
  , "1dc203a9617d20e41f831b9c9aea555e5b04c0edec3baf310d9fbd91b833dd5a"
  , "68e37a7b965c1bca2c4b14332759e1382aac478ef9514a61665738692f161cec"
  , "519554be6b0e3c17a720f9bd3bbaac2832a9ee2670ec126ab13a914b429de35a"
  , "d45133ef6dbce8c792402f635f05290a95f1370f8505d3d26d55ff0d94dcdccd"
  , "33eafa46508115f50036abadd28f4ff7188e2cae67ba91c3ac7f3669b1004f2b"
  , "acaf08dba4f2fdf2f971ce637b104b0090999650e3b064af391ac85a7d2c0c8c"
  , "641535b97dcdf5bc7ebc21e56b8a420a6a5222be7736583aa601ca7a9b2e16db"
  , "312a04595a976cfe24c7ebf4a043cd108f017dabebda6f980abd13cbb58bce61"
  , "01165f699fa0510f98972bc55377cb1d423d5c627c26976e6bfeaefacdb3a472"
  , "18c63ed602bde74f9f212125f6acc5fcd2a5bf56a7ed170011ede1131f3ccb6d"
  , "19450a17fb203065b98ae4501adc0a94015536be77a1bde1c62cbeeb88e887a0"
  , "2684cd9fb5b4ba3a50472ff32c06d93779eeb45d497dc1bcfa450871ae91aef9"
  , "721b0f548a239353e7a72bb1dc36ae506103e200f3137dde2b86efcd0cc2e0e1"
  , "74f5e0297c9a7e977daf096db7b9cbef1dbf90f73a7588cf7ff48402b82a1939"
  , "7d871931b9e7ae5cdb354740081fdbc0c7f4b9aac9b99bec5b153811b9d852ad"
  , "e9fcdca784c2c09083042e03f1f3429178018cc97cec5b657f173906968202cb"
  , "fa5c8fe8a22b580a626501ca4eaae1032a85c3722c3fe4eaba058ffe0914241b"
  -- KD1: owned and full stock twin.
  , "70eae9b9f336f268dd21b35dc12c4546603096f7b1fc1d09c6f1c0ad4509cf12"
  , "338884cc50a5ccb04a0616d1e00b8c66ff974bbd954452fa31f215626e6e44fe" ]

-- | The loader-A stock runs K4 replaces, with the digest of their bytes in the pinned 1.50 loader: the service run
-- from the pattern check `0x480cc` through timed wait, and create and delete. Loader B stays stock.
flagRuns :: [(String, Word32, Int, String)]
flagRuns =
  [ ("service", 0x480cc, 0xd6c, "c7600422e1c10ca37b307fead8395f5ca79fe2d4a6543461d4713358ccb09194")
  , ("config", 0x4d39c, 0x100, "f3368eddeec69556601d3f1466b3fd02729e563f525aa56038cadbf07a41feac") ]

-- | The K4 domain-A bank body's link base, above K3's semaphore page, and the `xm1_trace_wire::flag_progress` page
-- with its staged magic, which the build id follows.
flagBankStart, flagPage, flagPageMagic, flagPageBytes :: Word32
flagBankStart = 0xb1b000
flagPage = 0xb1e000
flagPageMagic = 0x31475046
flagPageBytes = 0x880

-- | K4: loader A's owned flags over their stock runs, their bodies appended to the record at `flagBankStart`, and
-- the counter page's magic and build id. The record body takes the parent's bytes up to the bank, K3's semaphore
-- page magic among them. The twin carries the record change alone.
composeColdFlags :: B.ByteString -> [B.ByteString] -> B.ByteString -> IO AppendStage
composeColdFlags parent runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = flagBankStart
      end = start + fromIntegral (B.length bank)
      extents = zip flagRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      gap = atOffset parent priorEnd (fromIntegral (start - priorEnd))
      semaphoreMagicAt = fromIntegral (semaphorePage - priorEnd)
  H.ensure (length runs == length flagRuns && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    "a flag run is not the stock loader's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= semaphorePage && semaphorePage + semaphorePageBytes <= start && end <= flagPage
    && build /= priorId && not (B.null bank)
    && B.all (== 0) (B.take semaphoreMagicAt gap) && B.all (== 0) (B.drop (semaphoreMagicAt + 4) gap)
    && B.all (== 0) (atOffset parent start (fromIntegral (flagPage + flagPageBytes - start))))
    "the flag bank body or its counter page is not zero-backed above the parent body and K3's semaphore page"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (start-first)) <> bank))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (flagPage, atOffset parent flagPage 8, U.putWord32 flagPageMagic <> U.putWord32 build)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, end), (flagPage, flagPage + 8)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= flagPage, "bytes" .= flagPageBytes, "magic" .= flagPageMagic, "build_id" .= build]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `flagRuns` entry and `PREFIX-bank.bin`.
stageColdFlags :: FilePath -> FilePath -> FilePath -> IO ()
stageColdFlags bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) flagRuns
  bank <- H.readRegular (fromIntegral (flagPage - flagBankStart)) (prefix ++ "-bank.bin")
  H.ensure (sha parent `elem` flagParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdFlags parent runs bank
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-flags-sd.json", report)]

-- | The K4 images (file service with K5's helper and then K6's own-first journal fields) the helper stage accepts: owned and full stock
-- twin, then K4's spurious-timeout, lost-set, handler-domain and C1 delete controls, then K3's queue-full,
-- pool-refusal, K1 capacity, signal-loss, bus-lock timeout, handler-signal and C1 delete controls under K4.
helperParents :: [String]
helperParents =
  [ "48b24968941b32b6568691eb8399e13d71dfc44bd0d2a0805720ab73a5837b97"
  , "2bab9b56c1009de837f8cba4c9ca7b47ac738cd03e2d2e6e9d8a35ee450990b5"
  , "91c42236954b7b7dddd32dfdffd361994f4be0032982297c5cea8f59bcacffd1"
  , "5e7a9c942a35ba971620e71e5d3378e53c6526aa05de04ddc48bb76fb8a7ee6d"
  , "64c993beb01576399bbfee2aacdc066194e67d8d1973cc8f9dcd704cd8c671cf"
  , "7414b7a4e81a0fbadac034cc9f0a8049cc3c4c56bf080b088db6e39b96518885"
  , "70ce90f3eb1a093c732e70a66d6862e93b897ffa52e9f639e0c5263090622b4b"
  , "f2f73bee18d9c2c52b808682a8ce9bbccef58a8e72718422e35cbc61b0a4e26b"
  , "6c6f8a9fbecfc6514978b81cd22e5ca5999d8aa1dd0a1bfd16450060d9da71c3"
  , "6ac2918b3af2519255d551db22ddda0e07ce6a14003b3c104cf02870afb8d376"
  , "ac21a8a790a35d161362b9e9aec7a61c608700a67cfe54375b8a505e1e070bce"
  , "eb7c024a3503138b80bed98bb675a1807d151a55d4856bef80200db0adcd381f"
  , "9a10d1af6e0edc17afb3790da31912c94760c7a7b72caceae4162368c5fd50f6"
  , "34a6c294c0ddbbd7c84addb25827a73abf9c5db97289af0e95f7e06008e7982a"
  , "8d8d36d1a32b74c0e2b29253c6c08152a3c63c648c9eb982774bc8823ae5d44c"
  , "23e814cf54c8722cb00f9c7c6f5c71a46ad681504179674f27ef978ff8f1e1ae"
  , "b9730adb248de0302d5ba6171f16f60cb73d829542bfd57a58b8ab86c013afae"
  , "a160461ef7ade4f0647da448670eabda4397b5652132d9b66ab832f261fbd8dd"
  , "976e0a38acf23110f629fa9ba6057241acf6f6bbd2598c71bc18f4b1ad788f09"
  , "5e75397ce8d724bc73c8448a74b2174241f7f2f2edf7b613a31078e803b4b567"
  , "7db137db9c3ef69f733e07181330cdba9a0c2a762cbff8ef3af28416b370c223"
  , "611c5c876e20fe76af4bd91f5ee998fd0cc5834795869b65a1d141f1cf1f297f"
  , "76833182ba9b10909226403ca239c2e17b20dccf84059a37c28a8e7021ffbe2c"
  , "5cc52656546658d206117f37756c58df303f1b64fb422475149a25bbae62cc1a"
  , "59d80a25d1147bab3c03daa562ae2ee7be67370a28bb6e759df48726b4fbf6fd"
  , "84eb4941099262683a873e71021934c1cff222efee14ef2a4c86d92c201ca44f"
  , "1166c28deb36ccfdd08225e74cdd35c5f28239170aaaff06f6e17037ab6c9a0d"
  , "17f843128c623642fc6a557858d125a2bfcdf5e5ee9a0877cfcd8cc2d1183d83"
  , "2f4f4b56366ecbbeecf6c3c93f9e955cb0ae87fe33b92d45e1656bf50f3ab0c3"
  , "4a7c02b3c29714093c0063b2c34d16e69095b6bd6f08088f415e15d493a7ba43"
  , "4fba35a4590a9faa0ee550ae05e5bd457a5fcf426d8775d051cb92f04f5b0dbc"
  , "73ec6add212b9fc4149e30728b80cd86e5a6f661741acd986d66bbf80e2af3c3"
  , "789578e8188e7973f8b8ab354199b33500a33deb2fc50b04c29eaec30796cbc4"
  , "7982c9598e5963f3f64d30d3277ee030cd290346fed535a4bc5afd6a14fb6ea2"
  , "7a0efff8ce8fb148d1e7acaaa91cc89948000056acf8b57a941424d646fd874c"
  , "81b64477a7ed33d11d56d3825d74fd1fc765ed8d676cad952dac77d54109a40b"
  , "aabed702b5be5adc4b28e057766dee5f5230f1ab10a32487515ba4860728889d"
  , "aadf8c5c7388477a0ecbfc15463bc87d7d11acaeb78bcc97ae865daef36ca6e3"
  , "b21311a8ad0425817a63f816b147af6aac145c8c9b68ef8760ceb70c9f916e76"
  -- KD1: owned and full stock twin, also the parents of K5's short-arm control.
  , "7cb2f5407cf69c33e0f48b36a9e3ffc6e2ab2830830c4f8c947fe23b42ade8b8"
  , "50b3ace3b24bf1273eda214070cfcb1ffaa689507aa73482bfd418d2904ab90b" ]

-- | The loader-A stock runs K5 replaces, with the digest of their bytes in the pinned 1.50 loader: arm and release,
-- then forced release and both enqueues. The delay callback `0x44634` and forced-release core `0x446fc` between
-- them, and loader B, stay stock.
helperRuns :: [(String, Word32, Int, String)]
helperRuns =
  [ ("low", 0x444e4, 0x150, "5ae592b5e544b2b5c44e69034f2a1b8b2cd7b75f755594462293e5353672a06c")
  , ("high", 0x44744, 0x27c, "afb5c5a873cf1ba039e34ff886ea7a59c82af107620555f4d5cc33f39ec83ef8") ]

-- | The K5 bank body's link base, above K4's flag page, and the `xm1_trace_wire::helper_progress` page with its
-- staged magic, which the build id follows.
helperBankStart, helperPage, helperPageMagic, helperPageBytes :: Word32
helperBankStart = 0xb1f000
helperPage = 0xb20000
helperPageMagic = 0x31475048
helperPageBytes = 0xec

-- | K5: loader A's owned wait helpers over their stock runs, their bodies appended to the record at
-- `helperBankStart`, and the counter page's magic and build id. The record body takes the parent's bytes up to the
-- bank, K4's flag page magic and build id among them (zero in K4's twin). The twin carries the record change alone.
composeColdHelpers :: B.ByteString -> [B.ByteString] -> B.ByteString -> IO AppendStage
composeColdHelpers parent runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = helperBankStart
      end = start + fromIntegral (B.length bank)
      extents = zip helperRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      gap = atOffset parent priorEnd (fromIntegral (start - priorEnd))
      flagPageAt = fromIntegral (flagPage - priorEnd)
  H.ensure (length runs == length helperRuns && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    "a helper run is not the stock loader's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= flagPage && flagPage + flagPageBytes <= start && end <= helperPage
    && build /= priorId && not (B.null bank)
    && B.take 8 (B.drop flagPageAt gap) `elem` [U.putWord32 flagPageMagic <> U.putWord32 priorId, B.replicate 8 0]
    && B.all (== 0) (B.take flagPageAt gap) && B.all (== 0) (B.drop (flagPageAt + 8) gap)
    && B.all (== 0) (atOffset parent start (fromIntegral (helperPage + helperPageBytes - start))))
    "the helper bank body or its counter page is not zero-backed above the parent body and K4's flag page"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (atOffset parent first (fromIntegral (start-first)) <> bank))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (helperPage, atOffset parent helperPage 8, U.putWord32 helperPageMagic <> U.putWord32 build)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, end), (helperPage, helperPage + 8)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= helperPage, "bytes" .= helperPageBytes, "magic" .= helperPageMagic, "build_id" .= build]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `helperRuns` entry and `PREFIX-bank.bin`.
stageColdHelpers :: FilePath -> FilePath -> FilePath -> IO ()
stageColdHelpers bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) helperRuns
  bank <- H.readRegular (fromIntegral (helperPage - helperBankStart)) (prefix ++ "-bank.bin")
  H.ensure (sha parent `elem` helperParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdHelpers parent runs bank
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-helpers-sd.json", report)]

-- | The digests of the plain K5 build's (`//replacement/rtos_objects:k5-a-runs`) low and high runs and bank, as KD1
-- links it over the shared wait release.
plainHelperDigests :: [String]
plainHelperDigests =
  [ "4861e32c5b1ee99a29474524c47c03343cdb81893c8036fd2a5eb8b7562b7f9e"
  , "656482a8f848464b5a23e389f545b8ad6c0e3b04353209a755c469f2b5a70a08"
  , "4d366425a1e1922bcec961d8abfe8082e824110918ed8f7874111085b650a58c" ]

-- | K5's `usb-rows` build in place of the plain build. The parent's helper runs must hold the plain build's words
-- wherever those are not the `udf` fill (later stages use the fill), and its bank the plain bank with zeros above it up
-- to the helper page. The run words where the two builds differ, all outside the fill, and the bank body are
-- replaced, and the record takes a new build id. The pages and the rest of the body are the parent's.
composeHelperRows :: B.ByteString -> [B.ByteString] -> [B.ByteString] -> B.ByteString -> IO B.ByteString
composeHelperRows parent plainRuns runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      -- The length of the bank `plainHelperDigests` names.
      plainBankBytes = 3176
      region = fromIntegral (helperPage - helperBankStart)
      parentBank = atOffset parent helperBankStart region
      -- `udf #0`, the link scripts' `=0xf000f0e7` fill.
      fill = 0xe7f000f0
      wordsOf bytes = [U.word32At bytes i | i <- [0, 4 .. B.length bytes - 4]]
      runWords = [ (at + 4 * i, p, plain, new)
                 | ((_, at, _, _), plainRun, rowsRun) <- zip3 helperRuns plainRuns runs
                 , (i, (plain, new)) <- zip [0 ..] (zip (wordsOf plainRun) (wordsOf rowsRun))
                 , let p = U.word32At parent (fromIntegral (at + 4 * i)) ]
      rows = [(at, U.putWord32 p, U.putWord32 new) | (at, p, plain, new) <- runWords, new /= plain]
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (length runs == length helperRuns && length plainRuns == length helperRuns
      && and (zipWith3 (\(_, _, bytes, _) plainRun rowsRun -> B.length plainRun == bytes && B.length rowsRun == bytes) helperRuns plainRuns runs)
      && map sha plainRuns == take 2 plainHelperDigests)
    "the plain K5 runs are not the pinned build's or a usb-rows run differs in length"
  H.ensure (and [p == plain | (_, p, plain, _) <- runWords, plain /= fill] && and [plain /= fill | (_, _, plain, new) <- runWords, new /= plain])
    "the parent's helper runs differ from the plain build's outside its fill, or the usb-rows runs differ inside it"
  H.ensure (sha (B.take plainBankBytes parentBank) == plainHelperDigests !! 2 && B.all (== 0) (B.drop plainBankBytes parentBank)
      && B.length bank <= region && priorEnd >= helperPage)
    "the parent's K5 bank is not the plain build's with zeros up to the helper page inside the record body"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior) && build /= priorId)
    "parent record differs from its CRC or bounds"
  let below = atOffset parent first (fromIntegral (helperBankStart-first))
      above = atOffset parent helperPage (fromIntegral (priorEnd-helperPage))
      padded = bank <> B.replicate (region - B.length bank) 0
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (below <> padded <> above))
  owned <- composeChanges parent ((Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record) : rows)
  _ <- checked (Charger.prove owned)
  pure owned

-- | Reads `PREFIX-<run>.bin` for each `helperRuns` entry of the plain and usb-rows builds, and the usb-rows
-- `PREFIX-bank.bin`.
stageHelperRows :: FilePath -> FilePath -> FilePath -> FilePath -> Maybe FilePath -> IO ()
stageHelperRows bootPath sysPath plainPrefix prefix twinPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  let readRuns p = mapM (\(name, _, bytes, _) -> H.readRegular bytes (p ++ "-" ++ name ++ ".bin")) helperRuns
  plainRuns <- readRuns plainPrefix
  runs <- readRuns prefix
  bank <- H.readRegular (fromIntegral (helperPage - helperBankStart)) (prefix ++ "-bank.bin")
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  owned <- composeHelperRows parent plainRuns runs bank
  let imageId image = U.word32At image (fromIntegral Layout.imageBase + 16)
  twinFields <- case twinPath of
    Nothing -> pure []
    Just _ -> writeStageTwin parent twinPath (imageId parent) (imageId owned) owned
  writeColdStage bootPath sys owned [("cold-helper-rows-sd.json", flip withFields twinFields $ object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "ffboot_sha256" .= sha owned
    , "ffsys_sha256" .= coldSysDigest, "build_id" .= U.word32At owned (fromIntegral Layout.imageBase + 16)
    , "bank_sha256" .= sha bank
    , "run_words" .= [object ["pc" .= at, "plain" .= U.word32At plain i, "owned" .= U.word32At owned (fromIntegral at)]
                     | ((_, start, _, _), plain, rowsRun) <- zip3 helperRuns plainRuns runs
                     , i <- [0, 4 .. B.length rowsRun - 4], U.word32At rowsRun i /= U.word32At plain i
                     , let at = start + fromIntegral i] ])]

-- | The K5 images the own-first stage accepts: owned and full stock twin, then K5's controls and the K3, K4 and K5
-- controls rebased under K5.
ownFirstParents :: [String]
ownFirstParents =
  [ "031a9c78c98a1dd1dd3fc745803d41e9ad49c1402edac0082cc6fa57de51f43f"
  , "8e21ed9a4729f41092b65e197ffb973b61ad7a081d9d6c31496f62346a00a0c2"
  , "dc152d04c3b3a02555efa29d6a0169a02363cff8868178b825dc44618cca4820"
  , "8c8cd35375f4cf0488ba91f445ee3906196fcbcda9540a67d5aaa97c4a7d8f79"
  , "2fdea511d5798ac3362005885c61c913dadb9864194ef74a7a81ef078d3cd979"
  , "635d32f7459890751740968d82d89a5758bd10642fa8e084608a26f1f94b7d84"
  , "f4f908c4cb5bdadbca565d0d1b42c6d5e3f2a49180d3eed40d7acac1b73e9a5e"
  , "789e7b5fddc93d4d170ed434c11fe7a0b7a0c21ff53574ea8614272917bac9b8"
  , "2ce852a8209b812635fed65ee4aef61d0288aaf24034b453b90630b39ebb30a0"
  , "e28b342046ff658a525a97e596b0cb790b5a8ac8329def0fb6f511676f512e57"
  , "ff3ef8732c5f2e662b969ec853448e10905da0be5b25e52b58de5e79b9d3c387"
  , "aead629a3fe38a3645308298a618a8540523d5c34239d9cc5c16203d21e38820"
  , "94380886b6cae69af82bae2872c3b027a45b823496447b5f5a47661890cfcad6"
  , "caa4f620e541871e52198d8584cb5ba955636bc13cc548ad6b4e865ca17b7333"
  , "daa618a690130d5a38db949827b4065b710ea91fbcbc6c9443abb6e46621fda2"
  , "058f8d13f6a774b7f617294d23da902e32c7f235a7e8357918343cc7264bcbeb"
  , "0b3198385240cd8a97dc5cc945777480d26a8b3f636a37c04093485937e8a531"
  , "0c01e4913af6f9520168571529bbd64ec3da8eb5ac5e13e92bab957468c64da5"
  , "319e4a2b2513854b5751c66f31d541fcb453d3ab56506de15a4d4091fa4aa6ca"
  , "36205c737c66cdaaa18024af38287afda6c4a6e2325c5d4b169797eb90ca2088"
  , "4d611868208cc99e9d2ebbcd75136095b34e2c13a95a3d17e0065fbda8caadfb"
  , "58ad0a68133ac50c357ceb80da1758d0c0c7ccb29dee44426708bb13ef0f0e7e"
  , "6324034d0b4e2129a3904787c5b6dabc543d561137d54f6fcc909a3714a69bba"
  , "6b433b5f722289c438eec6418262c063c2f97128ba54940a639a567a58f87233"
  , "6eb67a7fb4ff5a748cca6baafff446e0475aa8eb63fe1e823b1605a94319fbc5"
  , "71284b38ecc2d188f63dfa40779dd8c2028ab0c5a2ebb5d0ad212065daf7b517"
  , "71603edd29f366de00d0f27c8444a186412735828b7225e2e0634c38e6f7c578"
  , "7e8f1f203e61cf1ac75084fe6fc88b4c37d7adf625b1a8faace33287d8ceb0bc"
  , "946f1107e88344fcb85a91d00d6f594c1a09ebc29b643a821fb69183e50b4946"
  , "ba5398eab64cf278754a09610e8dcdd0a9d731bd19ba18c4a1edad7c41ba8fcf"
  , "e41325f554c77ef56e64189d4443866a2dabaebebd09f65d8db9308b27d92769"
  , "ff98fd9c90a7b2196697da4aedb4be9838ae8b363960a0953fb08900e215a5b8"
  -- KD1: owned and full stock twin, then K5's short-arm control.
  , "11bcb6bbcf67b95b78d8ab463a3d787aaae3d85e2fc52f33e95a5b1f7a385a08"
  , "abf684a7e5becede064230f81d0da3a82005313b1986f923266d7e1056c1ff4e"
  , "04cc42c4045ca395378fb7cf05bc5b402e71994d4f185b4143790f2c5e16e404" ]

-- | The loader-A runs K6 replaces, with the digests their bytes may hold in a K5 parent: the own-first slots and
-- global-lock entries are stock in both roles; `[0x411d0,0x412bc)` of the wrapper run is K2's retired `udf` fill in
-- an owned parent and stock pool-allocate code in a stock-role twin.
ownFirstRuns :: [(String, Word32, Int, [String])]
ownFirstRuns =
  [ ("masks", 0x41140, 0x8c, ["68b91a1c2d37ceb7046d341690e331b90f1f3297ec575640b006eeb1e4f685e2"])
  , ("wrappers", 0x411d0, 0x150, [ "b3437de601244dad0b974989383807990b4e0635d5fdd6afb2f5ba8b39e18712"
                                 , "6ec27614caaca95fdf6890115267557f23730e000182155b6ad8cda313ad7ce9" ])
  , ("lock-helpers", 0x427d4, 0x5c, ["44667646d1e10f7c4855b5d61ec40209bdb20e9588a90f4003596dccefc464ec"])
  , ("slot-60", 0x47540, 0x40, ["ea26c469ad2a226e0c24d7b3540c2c714996ddfc1101e616ba831f0e287fe76b"])
  , ("time", 0x4bd4c, 0xf0, ["12a928075aa76eb53f14ebcd28ff8249622ff47b548ab8631a8f9c63f6f73fd9"])
  , ("task-ids", 0x4c620, 0x11c, ["692a5c9922d770b0923790ed9a346dc7f784c0be2f9ffd853bfb7a31a3f011d3"])
  , ("cpu-lock", 0x4c8ac, 0x130, ["770fbff36260b4553fac7db4857d41214f98c51e73fd548110204a9971bf5541"])
  , ("senses", 0x4cbd8, 0xbc, ["8134157b0b3577a0221f9ca0de3fe1e6cd9f060efb79eca29fa126258fb65537"]) ]

-- | The `xm1_trace_wire::own_first_progress` page with its staged magic, which the build id follows.
ownFirstPage, ownFirstPageMagic, ownFirstPageBytes :: Word32
ownFirstPage = 0xb20100
ownFirstPageMagic = 0x3150464f
ownFirstPageBytes = 0x20

-- | K6: loader A's own-first slots and global lock over their stock runs, the record's build id and the counter
-- page's magic and build id. The record body is the parent's, K5's helper page magic among it. The twin carries the
-- record change alone.
composeColdOwnFirst :: B.ByteString -> [B.ByteString] -> IO AppendStage
composeColdOwnFirst parent runs = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      extents = zip ownFirstRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (length runs == length ownFirstRuns && all (\((_, at, bytes, digests), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) `elem` digests && owned /= atOffset parent at bytes) extents)
    "an own-first run is not the K5 parent's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= helperPage && build /= priorId
    && B.take 8 (atOffset parent helperPage 8) `elem` [U.putWord32 helperPageMagic <> U.putWord32 priorId, B.replicate 8 0]
    && B.all (== 0) (atOffset parent (helperPage + helperPageBytes) (fromIntegral (ownFirstPage + ownFirstPageBytes - helperPage - helperPageBytes))))
    "the own-first counter page is not zero-backed above K5's helper page"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (ownFirstPage, atOffset parent ownFirstPage 8, U.putWord32 ownFirstPageMagic <> U.putWord32 build)
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (ownFirstPage, ownFirstPage + 8)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "page" .= object ["start" .= ownFirstPage, "bytes" .= ownFirstPageBytes, "magic" .= ownFirstPageMagic]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `ownFirstRuns` entry.
stageColdOwnFirst :: FilePath -> FilePath -> FilePath -> IO ()
stageColdOwnFirst bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) ownFirstRuns
  H.ensure (sha parent `elem` ownFirstParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdOwnFirst parent runs
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-own-first-sd.json", report)]

-- | The K6T images (K6 with K7a's task journal fields, then the file-service tail) the task-service stage accepts:
-- owned and full stock twin, then K6's lock-leak control and the K3, K4 and K5 controls rebased under K6T.
taskParents :: [String]
taskParents =
  [ "0c311a0d5290c0c1df1172b7f8217613cd2c5cb4b40c8a9cf33aa5a677ff77b8"
  , "0dca2521494e8a15b7057a1c9d19aa36f8daf48a008665dc53084f7037f4f074"
  , "27a2d389d97ea3632cf6dfa3917f0be9ef787cd80c7e2f3e6ad0b932de6cde8d"
  , "3761c8d3dddce295bdcdcb2fcb3177e600e9784d14a7dc89d85b5072b05a7a54"
  , "40087b1af9644f00c9d1045d3a826f4a41029a475f1bb2515abe23c37200b531"
  , "46d6294e8965c915b45bfccf15fe5150f3606bd140586dd03c8537d0b1e93f4b"
  , "5084610ade821e465b2028102905e6cf02dad11f31c44752908f1e49cf1e2d69"
  , "667590386e69ab6494d5b5717c77738be7fb902525d61900ef5e0c25eea3cf2a"
  , "9060acfb1b33131c17ea1cc748ba8cdb1ce187be50bd4347563b12b7a2c05c2f"
  , "97d61252b5ce07bfa6b7b4f8b9c04ebd0af0d6386f0d3ffa7639eb3eb8a91d89"
  , "999b892d453dab3038871ebdbb0baa5b364a9527ced952d899c580643a666c4d"
  , "9ad3c6713db030d4584394259f6bbd6ad9582991f7a6e727a6ef36f2442f559b"
  , "a7fe84cebe97e489f6ef6dec0c0649050fb4859863c84760bc9a1476d6b8cb47"
  , "a9d6b90bc3f4856c66a56b540b5eed11c097fe3edf27b6c744982a2b2c2f917e"
  , "abfcedca4ce5813a5cb8f5e370b12ecab226b06eacb83daf8de9814fe9fe3481"
  , "be7ae23a017ec462b61499ace00874e601e2398de3bad186076bd68d5b9dc1f4"
  , "ebf62ca5a30f6c3339166d91a7d8996c2458e75580e0e06436d9c903d9a362da"
  -- KD1's K6T: owned and full stock twin, then K5's short-arm control under K6T.
  , "d57b2b95c824356cae2c12889eee26238ff92551d433f0f71948476ccbd7904b"
  , "eedc57562679dc3b309e5cfd48833eca6d1e0d0f8d8f618e57371e12f2d6e4fc"
  , "c2f8897f5a9763dc7f1627541d4a551357b9c140096f5877d984debfdee6c126" ]

-- | The loader-A runs K7a replaces, with the digests their bytes may hold in a K6 parent: the S3a, S3b and S3c
-- extents are stock in both roles; the count routines' runs in K5's retired run `[0x44744,0x449c0)` are K5's `udf`
-- fill in an owned parent and stock enqueue code in a stock-role twin.
taskRuns :: [(String, Word32, Int, [String])]
taskRuns =
  [ ("exception", 0x441b4, 0x164, ["0314168bbdaa1df8da9ee29637d14f2093f5679b8bc49c4ae8abb9a375fa3387"])
  , ("note", 0x44810, 0xd4, [ "74400a09d6c9e746cf824923df8ef1f30df37a8f784fcbc4a070dab8886ce0bf"
                            , "2134d50fa0870de18d9a17fa360bf5c4d98848152e56cb22964cd52b0f7adc6d" ])
  , ("gate", 0x448f4, 0xcc, [ "6fbbd24028cafef38d15a8fb829cb00c4d343efbbea46413c35c6af567ad4169"
                            , "42bd9c110afb8ce4b727006b5969b014cc3d98a83b59f0330ccb3fdb3ddf0ab6" ])
  , ("activation", 0x44f2c, 0x5c4, ["0d324bd93b720213c81d1e8f8b50c9bbcac3b46eca87ffa68fbdf45ac365eeaa"])
  , ("priority-sleep", 0x45b40, 0x314, ["4d269ae5e3ce19a3d4e3be737f2d76e69102d42781ff796db0ccc83fd19b86c3"])
  , ("wake", 0x46004, 0x530, ["3a2f3b31555677cf473a8d3079c63c05c8fa49ce3e04cf7ccc1d91f667102b0c"])
  , ("suspension", 0x46a00, 0x448, ["03be3728a3e999264aca9529c49819832c37a14a824bd2c1c785c612c98a3560"])
  , ("exception-services", 0x46fcc, 0x574, ["6f0b18aebbbe418f16cf695d42aed5d583ebc99354ee914af7e57887682ebf8f"])
  , ("rotation", 0x4c28c, 0x394, ["70e25b8d909bed4405b7531e0f8faf1571ad598f965703567369894818b2bc24"])
  , ("dispatch", 0x4c9dc, 0x1fc, ["aa4789fbb4d97dad46d1bf82c19193e8628a67c0cb06740b768617acd93a20db"]) ]

-- | The `xm1_trace_wire::task_progress` page with its staged magic, which the build id follows.
taskPage, taskPageMagic, taskPageBytes :: Word32
taskPage = 0xb20200
taskPageMagic = 0x31504b54
taskPageBytes = 0xc0

-- | K7a: loader A's S3a, S3b and S3c services over their stock runs, the record's build id and the counter page's
-- magic and build id. The record body is the parent's, K6's own-first page magic among it. The twin carries the
-- record change alone.
composeColdTasks :: B.ByteString -> [B.ByteString] -> IO AppendStage
composeColdTasks parent runs = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      extents = zip taskRuns runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (length runs == length taskRuns && all (\((_, at, bytes, digests), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) `elem` digests && owned /= atOffset parent at bytes) extents)
    "a task-service run is not the K6 parent's or its linked image differs in length"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= helperPage && build /= priorId
    && B.take 4 (atOffset parent ownFirstPage 4) `elem` [U.putWord32 ownFirstPageMagic, B.replicate 4 0]
    && B.all (== 0) (atOffset parent (ownFirstPage + ownFirstPageBytes) (fromIntegral (taskPage + taskPageBytes - ownFirstPage - ownFirstPageBytes))))
    "the task counter page is not zero-backed above K6's own-first page"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      pageChange = (taskPage, atOffset parent taskPage 8, U.putWord32 taskPageMagic <> U.putWord32 build)
  owned <- composeChanges parent (recordChange : pageChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (taskPage, taskPage + 8)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "page" .= object ["start" .= taskPage, "bytes" .= taskPageBytes, "magic" .= taskPageMagic]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `taskRuns` entry.
stageColdTasks :: FilePath -> FilePath -> FilePath -> IO ()
stageColdTasks bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) taskRuns
  H.ensure (sha parent `elem` taskParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdTasks parent runs
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-tasks-sd.json", report)]

-- | Whether the parent bytes a bank slice at @start@ needs are zero. A parent body that ends below the counter pages
-- leaves `[priorEnd, start)` zero outside K5's, K6's and K7a's page heads. A parent body that runs through other bank
-- slices leaves zero the part of `[priorEnd, start)` there is and the slice's own state spans @own@.
bankSliceClear :: B.ByteString -> Word32 -> Word32 -> [(Word32, Word32)] -> Bool
bankSliceClear parent priorEnd start own
  | priorEnd <= helperPage = and [zero at | at <- [priorEnd .. start - 1], outsideHeads at]
  | otherwise = and [zero at | at <- [priorEnd .. start - 1]]
      && and [zero at | (low, high) <- own, at <- [low .. high - 1]]
  where
    zero at = B.index parent (fromIntegral at) == 0
    outsideHeads at = all (\page -> at < page || at >= page + 8) [helperPage, ownFirstPage, taskPage]

-- | KD1's full stock twins the witness stage accepts: K5 usb-rows over Core1Regions, then the same over K8's
-- lost-expiry and left-stopped controls and the Core1Regions no-sample control.
witnessTwinParents :: [String]
witnessTwinParents =
  [ "6a0ead91cadda4929e76d6b7b7fc60ac004adfa9bb49bad8eea971c5d26ad10b"
  , "750b0063a0ad80510e32e5fbfad31cf71f41bf4f6ebdb8b5d679ba175176776b"
  , "97920e0ffcefc5c9eb3c649fe45dc96ce348ae3ba4a79d28a42ce0e636bd245a"
  , "514ac593955a56ee7137554c124b141e51e8cdec8406bcf9135b68c58ce543dd" ]

-- | KD1's owned images the stage accepts, whose retired fill takes the stack-guard thunk: usb-rows over Core1Regions;
-- the same over the K7a controls, the K7b controls, K8's two controls and the no-sample control; and Core1Regions over
-- K5's short-arm control (no usb-rows). Over a full stock twin, which has no retired fill, the stage makes only the
-- stock-role twin.
witnessOwnedParents :: [String]
witnessOwnedParents =
  [ "6771f93a7aee05db3b3b167020ea9b67516ba2f94f47a070a06b21adc053ab81"
  , "88bfdad92bf14d36f04c4efa93d6ae15d1a8dccab5afdded5212228316ae146e"
  , "46978e1fd2ad2776ac7120dcb94085764d693ca35281ac0cb11849cbd6c6b662"
  , "f256a0443e9d08d0e57bc9f190eb0815c66c9c09ec360271a7c34fc93f4240c6"
  , "e8fdc1b110e8c45f66d009e9210713b767df2e30fa9389fd6d7eaffeae3876c3"
  , "59d181e5f2daa99a364eedec832823e4af26018a4c23ff9f8126342006d19a1e"
  , "1b0c2d786a7e12f824987e41cdabcb89c2547659dec562ec31353b165aeea8ee"
  , "a1c8324bfee61eaf79d7f840711ade05a81eeafcc2bed31d3aa195331ee20634"
  , "e132f637ca670f7f3945380df5c4e405b99f7ef84c3967e636ae03669e4cc961"
  , "bbf831199a2b75b0984bea5435ab9203abf9624a88cb4df10a7fa66098d6731c" ]

-- | KD2's parent: KD1's owned image before its witness stage.
kd2Root :: String
kd2Root = "6771f93a7aee05db3b3b167020ea9b67516ba2f94f47a070a06b21adc053ab81"

-- | The role of an image in KD2's chain: its FFBOOT or its stock-role FFBOOT is named by a manifest beside it or in
-- `lineage/` whose parents lead to `kd2Root`.
kd2Role :: FilePath -> B.ByteString -> IO LifecycleRole
kd2Role bootPath parent = do
  let directory = takeDirectory bootPath
  beside <- filter ("-sd.json" `isSuffixOf`) <$> listDirectory directory >>= mapM (H.readRegular 0x1000000 . (directory </>))
  carried <- map snd <$> parentLineage directory
  let manifests = rights (map eitherDecodeStrict' (beside ++ carried)) :: [StageManifest]
      descends digest = digest == kd2Root || any (descends . manifestParent) [m | m <- manifests, manifestFfboot m == digest]
      digest' = sha parent
  if descends digest' then pure LifecycleOwned
    else if any (\m -> manifestStockRole m == Just digest' && descends (manifestFfboot m)) manifests then pure LifecycleTwin
    else H.failH "the parent FFBOOT is not in KD2's chain"

inKd2 :: FilePath -> B.ByteString -> IO Bool
inKd2 bootPath parent = True <$ kd2Role bootPath parent

-- | `xm1_trace_wire::witness_progress`: core 0's block, core 1's block and the code bank.
witnessBlock, witnessCore1Block, witnessBank, witnessBankEnd, witnessMagic :: Word32
witnessBlock = 0xb20600
witnessCore1Block = 0xb20700
witnessBank = 0xb25000
witnessBankEnd = 0xb26000
witnessMagic = 0x314e5457

-- | Core 0's configuration words after the magic and build id (`page::core0` `HALF_BIT`, `FLAGS`,
-- `CALIBRATION_DELAY`, `QUIET`): 10-tick half-bits, the latch, W0 and the test-terminal arm, W0 300 ticks after the
-- latch, and the terminal due after 1000 quiet ticks.
witnessConfiguration :: [Word32]
witnessConfiguration = [10, 7, 300, 1000]

-- | The loader words the witness patches and their stock forms: the line-32 callback's `pop {r11, pc}` (its domain-B
-- twin stays stock) and each domain's exception dispatcher's `bl` to its log routine. Domain A's calls the core gate;
-- domain B's becomes `b .`, after the dispatcher has written B's record.
witnessTick, witnessFault, witnessTickB, witnessFaultB, popReturn :: Word32
witnessTick = 0x40b58
witnessFault = 0x40cf4
witnessTickB = 0xd0b58
witnessFaultB = 0xd0cf4
popReturn = 0xe8bd8800

-- | Stock `cpu_stack_guard_tick` (`0x69cc18`) parks in `b .` at `stackGuardPark` after a failed check, in tick
-- context inside `dispatch_enter_nested_critical`, with the failing task id in `stackGuardTask`. The witness branches
-- there to `stackGuardThunk`, in K2's retired run "blocks": `xm1_witness_panic::halt(Unit::StackGuard,
-- [stackGuardTask])`.
stackGuardPark, stackGuardTask, stackGuardThunk, stackGuardUnit :: Word32
stackGuardPark = 0x69cc3c
stackGuardTask = 0x828094
stackGuardThunk = 0x4b41c
stackGuardUnit = 0x10

-- | Where the K form places `Placement.coreGateWords`: K2's retired run "blocks".
coreGate :: Word32
coreGate = 0x4b448

-- | `Placement.checkWitnessPatches` with its `occupied` spans as report objects.
witnessOccupied :: B.ByteString -> [(Word32, B.ByteString)] -> Either String [Value]
witnessOccupied parent patches =
  map (\(start, end) -> object ["start" .= start, "end" .= end]) <$> Placement.checkWitnessPatches parent patches

-- | `movw/movt r1, stackGuardTask`, `ldr r1, [r1]`, `mov r0, stackGuardUnit`, `svc #0x57544e`, `b .`.
stackGuardThunkWords :: [Word32]
stackGuardThunkWords =
  [ 0xe3001000 .|. (stackGuardTask .&. 0xf000) `shiftL` 4 .|. stackGuardTask .&. 0xfff
  , 0xe3401000 .|. (stackGuardTask `shiftR` 12 .&. 0xf0000) .|. stackGuardTask `shiftR` 16 .&. 0xfff
  , 0xe5911000, 0xe3a00000 .|. stackGuardUnit, 0xef57544e, 0xeafffffe ]

-- | The witness: the tick and fault patch words, the K-form bank appended to the record at `witnessBank`, and core
-- 0's block head (magic, build id, configuration). The record body takes the parent's bytes up to the bank (its page
-- heads and earlier bank slices, zero elsewhere), so the block head is part of the owned body; the twin's body,
-- otherwise the same, carries neither the head nor the patch words.
composeColdWitness :: LifecycleRole -> B.ByteString -> B.ByteString -> [F.Symbol] -> IO AppendStage
composeColdWitness role parent bank symbols = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = witnessBank
      bankEnd = start + fromIntegral (B.length bank)
      end = max priorEnd bankEnd
      address name = F.symbolAddress <$> checked (F.lookupSymbol symbols name)
  linkedStart <- address "__witness_start"
  linkedEnd <- address "__witness_end"
  tickEntry <- address "xm1_witness_tick_a"
  faultEntry <- address "xm1_witness_fault_a"
  H.ensure (linkedStart == start && linkedEnd == bankEnd && bankEnd <= witnessBankEnd
    && all (\entry -> entry >= start && entry < bankEnd) [tickEntry, faultEntry])
    "the witness image is not the K form linked at its bank"
  stockFault <- checked (branch Call witnessFault 0x41668)
  stockFaultB <- checked (branch Call witnessFaultB 0xd1668)
  tickWord <- checked (branch Jump witnessTick tickEntry)
  faultWord <- checked (branch Call witnessFault coreGate)
  gateWords <- checked (Placement.coreGateWords coreGate faultEntry)
  guardWord <- checked (branch Jump stackGuardPark stackGuardThunk)
  let word at = U.word32At parent (fromIntegral at)
      thunkBytes = B.concat (map U.putWord32 stackGuardThunkWords)
      stockWords = [(witnessTick, popReturn), (witnessFault, stockFault), (witnessTickB, popReturn), (witnessFaultB, stockFaultB),
        (stackGuardPark, 0xeafffffe)]
      guardRows = [(stackGuardPark, U.putWord32 0xeafffffe, U.putWord32 guardWord),
        (stackGuardThunk, B.concat (replicate (length stackGuardThunkWords) (U.putWord32 trapFill)), thunkBytes)]
      faultRows = [(witnessFault, U.putWord32 stockFault, U.putWord32 faultWord), (witnessFaultB, U.putWord32 stockFaultB, U.putWord32 0xeafffffe),
        (coreGate, B.concat (replicate (length gateWords) (U.putWord32 trapFill)), B.concat (map U.putWord32 gateWords))]
      rows = (witnessTick, U.putWord32 popReturn, U.putWord32 tickWord)
        : (if role == LifecycleOwned then faultRows ++ guardRows else [])
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat (map U.putWord32 witnessConfiguration)
        <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
  H.ensure (all (\(at, stock) -> word at == stock) stockWords)
    "a witness patch site or its domain-B twin differs from the stock loader word"
  occupied <- checked (witnessOccupied parent [(pc, new) | (pc, _, new) <- rows])
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (build /= priorId && not (B.null bank) && bankSliceClear parent priorEnd start [(witnessBlock, witnessCore1Block + 0x100)]
    && B.all (== 0) (atOffset parent start (fromIntegral (B.length bank))))
    "the witness bank or its state blocks are not zero-backed above the parent body and its pages"
  let below = atOffset parent first (fromIntegral (start-first))
      blockAt = fromIntegral (witnessBlock - first)
      blockHead = B.concat (map U.putWord32 (witnessMagic : build : witnessConfiguration))
      above = atOffset parent bankEnd (fromIntegral (end - bankEnd))
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (B.take blockAt below <> blockHead <> B.drop (blockAt + B.length blockHead) below <> bank <> above))
  twinRecord <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss (below <> bank <> above))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      twinChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length twinRecord), twinRecord)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [twinChange]
  H.ensure (U.word32At owned (fromIntegral witnessTickB) == popReturn
      && all (\(at, stock) -> U.word32At twin (fromIntegral at) == stock) [(witnessTickB, popReturn), (witnessFaultB, stockFaultB)])
    "the staged image changed a stock domain-B witness site"
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, bankEnd),
                 (witnessBlock, witnessBlock + fromIntegral (B.length blockHead))]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
      site (pc, old, new) = object ["pc" .= pc, "stock" .= U.word32At old 0, "owned" .= U.word32At new 0]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= bankEnd, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "entries" .= object ["tick" .= tickEntry, "fault" .= faultEntry]
    , "block" .= object ["core0" .= witnessBlock, "core1" .= witnessCore1Block, "magic" .= witnessMagic,
        "build_id" .= build, "configuration" .= witnessConfiguration]
    , "page" .= object ["start" .= witnessBlock, "bytes" .= (0x100 :: Word32), "magic" .= witnessMagic, "build_id" .= build]
    , "patches" .= map site rows
    , "occupied" .= occupied
    , "stock_sites" .= [object ["pc" .= at, "word" .= U.word32At owned (fromIntegral at)] | at <- [witnessTickB]]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX.bin` and `PREFIX.symbols` (`//replacement/witness:witness-k`).
stageColdWitness :: FilePath -> FilePath -> FilePath -> IO ()
stageColdWitness bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  bank <- H.readRegular (fromIntegral (witnessBankEnd - witnessBank)) (prefix ++ ".bin")
  symbols <- H.readRegular 0x10000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  role <- if sha parent `elem` witnessOwnedParents then pure LifecycleOwned
    else if sha parent `elem` witnessTwinParents then pure LifecycleTwin
    else kd2Role bootPath parent
  AppendStage owned twin report <- composeColdWitness role parent bank symbols
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-witness-sd.json", report)]

-- | The K7a images the lifecycle stage accepts, with their role: KD1's K7a owned and full stock twin, its
-- lost-wake, lost-queued and no-dispatch-request controls, then K7a over K5's short-arm (zero-deadline) control
-- rebased under K6T.
lifecycleParents :: [(String, LifecycleRole)]
lifecycleParents =
  [ ("f236ef2899e93a09c9150697fcaea504ce51ddabbef8f22ff2b9c30a5cd01c4e", LifecycleOwned)
  , ("a531d6239686b4fc1d03086927a7e9d9d7f1d541f1a700cc3885a9d4447765b8", LifecycleTwin)
  , ("4880ebbe251b9864d77240bde677ebec20fe03cc78d0ea13ee1951fe2051b20b", LifecycleOwned)
  , ("4fc63ab75269ac15da4de20157ee4fcd5bc3958047eb4b8c2a2ca933d34ff8ac", LifecycleOwned)
  , ("5245b8cb2161be51290be03bba51ed5971e0084dd0ca51a2d13241bc8042f545", LifecycleOwned)
  , ("1452affb8e9141527e32875cc7f45146b92352325fcda0e29d54899b6e90622f", LifecycleOwned) ]

-- | A twin parent keeps its stock loader: the stage changes only its record body.
data LifecycleRole = LifecycleOwned | LifecycleTwin deriving (Eq)

-- | The loader-A runs K7b replaces, with the digest of their stock bytes, which K7a's parents and twins keep: the
-- timeout callback, the delay callback with the retired forced-release core `0x446fc`, the retired requeue leaf
-- `0x449c0`, then the S3d service extents.
lifecycleRuns :: [(String, Word32, Int, String)]
lifecycleRuns =
  [ ("timeout", 0x44318, 0x1cc, "032cfdc0cdfbc6a49016f47cdea7e696918ef42169d7bbd1a23c8da9473f1ffd")
  , ("delay-callback", 0x44634, 0x110, "80415199ba282eaf197912fdc4bfa726bed46164d4e7cf0fe3c6ab1f08be146f")
  , ("requeue", 0x449c0, 0x90, "733b4b04c988b69f66bd37ca9483f9baf15fe9e244ac2bc6e7e180e74e319a6e")
  , ("terminate-priority", 0x454f0, 0x650, "e2d249865343777b801f867ab4f60aeae8df791bd02a52e1ceb8e8d4740f4c48")
  , ("timed-sleep", 0x45e54, 0x1b0, "fc2b937c90ba15ce1bf01c7d3fa9b6e008778fc4819edc92720a173143bb1e7f")
  , ("release", 0x46534, 0x4cc, "125a55805618d97392d556c9a9feb16d7eb093c802b278ae8ec5e2a683ad3e5f")
  , ("delay", 0x46e48, 0x184, "21a96223b4b16caf3f2f6a8b4210c4218553972fbb41c59cb7ec63383262146a") ]

-- | The K7b bank body's link base and run end, and the `xm1_trace_wire::lifecycle_progress` page with its staged
-- magic, which the build id follows.
lifecycleBankStart, lifecycleBankEnd, lifecyclePage, lifecyclePageMagic, lifecyclePageBytes :: Word32
lifecycleBankStart = 0xb21000
lifecycleBankEnd = 0xb23000
lifecyclePage = 0xb20300
lifecyclePageMagic = 0x3150434c
lifecyclePageBytes = 0x100

-- | A rebuilt unit's bytes at an address, beside the bytes its parent stage linked there: K2's and K5's runs and
-- bank bodies after the shared wait release. The shorter image reads as zero past its end.
data Refresh = Refresh Word32 B.ByteString B.ByteString

-- | The rows a refresh changes, one per maximal run of differing words.
refreshRows :: Refresh -> [(Word32, B.ByteString, B.ByteString)]
refreshRows (Refresh at old new) = go 0
  where
    len = max (B.length old) (B.length new)
    pad bytes = bytes <> B.replicate (len - B.length bytes) 0
    (old', new') = (pad old, pad new)
    differs offset = B.take 4 (B.drop offset old') /= B.take 4 (B.drop offset new')
    go offset
      | offset >= len = []
      | not (differs offset) = go (offset + 4)
      | otherwise =
          let end = maybe len id (find (not . differs) [offset, offset + 4 .. len - 4])
          in (at + fromIntegral offset, B.take (end - offset) (B.drop offset old'), B.take (end - offset) (B.drop offset new'))
               : go end

-- | K7b: loader A's S3d services and tick callbacks over their stock runs, the bank body at `lifecycleBankStart`,
-- the counter page's magic and build id, and the refreshed K2 and K5 bytes. An owned parent takes every change; a
-- twin parent takes the refreshed bytes inside the record body and the bank. The record body runs to the bank's end.
composeColdLifecycle :: LifecycleRole -> B.ByteString -> [B.ByteString] -> B.ByteString -> [Refresh] -> IO AppendStage
composeColdLifecycle role parent runs bank refreshes = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = lifecycleBankStart
      end = start + fromIntegral (B.length bank)
      extents = zip lifecycleRuns runs
      runRows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      refreshed = concatMap refreshRows refreshes
      inBody (at, _, _) = at >= first
      applied = if role == LifecycleOwned then refreshed else filter inBody refreshed
      build = R.crc32 (U.putWord32 priorId <> bank
        <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- [(at, B.empty, owned) | ((_, at, _, _), owned) <- extents] ++ refreshed])
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
  H.ensure (length runs == length lifecycleRuns && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    "a lifecycle run is not the stock loader's or its linked image differs in length"
  H.ensure (all (\(at, old, _) -> atOffset parent at (B.length old) == old) applied)
    "a refreshed span does not hold the bytes its parent stage linked"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (priorEnd <= helperPage && end <= lifecycleBankEnd && build /= priorId && not (B.null bank)
    && B.take 4 (atOffset parent taskPage 4) `elem` [U.putWord32 taskPageMagic, B.replicate 4 0]
    && B.all (== 0) (atOffset parent (taskPage + taskPageBytes) (fromIntegral (lifecycleBankEnd - taskPage - taskPageBytes))))
    "the lifecycle page or bank is not zero-backed above K7a's task page"
  let pageChange = (lifecyclePage, atOffset parent lifecyclePage 8, U.putWord32 lifecyclePageMagic <> U.putWord32 build)
      bankChange = (start, atOffset parent start (B.length bank), bank)
      inPlace = if role == LifecycleOwned then pageChange : runRows ++ applied else applied
  body <- composeChanges parent (bankChange : inPlace)
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss (atOffset body first (fromIntegral (end-first))))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      outside = [row | row@(at, _, _) <- bankChange : inPlace, at < first || at >= end]
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : outside)
  twin <- composeChanges parent (recordChange : [row | role == LifecycleTwin, row <- outside])
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, end)] ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- outside]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= lifecyclePage, "bytes" .= lifecyclePageBytes, "magic" .= lifecyclePageMagic, "build_id" .= build]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "refreshed_spans" .= [object ["start" .= at, "end" .= (at + fromIntegral (B.length new)), "applied" .= ((at, old, new) `elem` applied)]
                           | (at, old, new) <- refreshed]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each `lifecycleRuns` entry and `PREFIX-bank.bin`; each `ADDRESS=OLD,NEW` argument
-- is a refresh.
stageColdLifecycle :: FilePath -> FilePath -> FilePath -> [String] -> IO ()
stageColdLifecycle bootPath sysPath prefix refreshArgs = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) lifecycleRuns
  bank <- H.readRegular (fromIntegral (lifecycleBankEnd - lifecycleBankStart)) (prefix ++ "-bank.bin")
  refreshes <- mapM refresh refreshArgs
  role <- maybe (H.failH "the stage requires an admitted parent FFBOOT") pure (lookup (sha parent) lifecycleParents)
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  AppendStage owned twin report <- composeColdLifecycle role parent runs bank refreshes
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-lifecycle-sd.json", report)]
  where
    refresh arg = case break (== '=') arg of
      (address, '=' : paths) | [(at, "")] <- reads address, (old, ',' : new) <- break (== ',') paths ->
        Refresh at <$> H.readRegular 0x10000 old <*> H.readRegular 0x10000 new
      _ -> H.failH ("a refresh is ADDRESS=OLD,NEW: " ++ arg)

-- | The bounded waits' code and tables (`replacement/witness/witness-spin.ld`, `witness-k.ld`).
waitBank, waitTables, waitEnd :: Word32
waitBank = 0xb28000
waitTables = 0xb29800
waitEnd = 0xb2a000

-- | The runs the bounded waits replace, with the parent's words: three claim-loop branches of the interrupt vector,
-- the core gate's fill and the critical section's spin.
waitRuns :: [(String, Word32, [Word32])]
waitRuns =
  [ ("vector", 0x40288, [0x1afffff2]), ("vector-core0", 0x4029c, [0x1affffed]), ("vector-claim", 0x402bc, [0x1afffff7])
  , ("gate", 0x4b434, replicate 5 trapFill), ("critical", 0x723690, [0x1afffff8]) ]

-- | Reads `PREFIX-<run>.bin` for each `waitRuns` entry, `PREFIX-bank.bin` and @tables@, the K-form witness's word
-- tables. An owned parent takes the runs; a twin parent takes the record body alone.
stageColdWaits :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdWaits prefix tablesPath bootPath sysPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, old) -> H.readRegular (4 * length old) (prefix ++ "-" ++ name ++ ".bin")) waitRuns
  bank <- H.readRegular (fromIntegral (waitTables - waitBank)) (prefix ++ "-bank.bin")
  tables <- H.readRegular (fromIntegral (waitEnd - waitTables)) tablesPath
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  role <- kd2Role bootPath parent
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = R.Bss (U.word32At header 20) (U.word32At header 24)
      priorId = U.word32At header 16
      priorBody = atOffset parent first (fromIntegral (priorEnd - first))
      end = waitTables + fromIntegral (B.length tables)
      rows = [(at, B.concat (map U.putWord32 old), new) | role == LifecycleOwned, ((_, at, old), new) <- zip waitRuns runs]
      build = R.crc32 (U.putWord32 priorId <> bank <> tables <> B.concat [U.putWord32 at <> new | (at, _, new) <- rows])
      zeros low high = B.replicate (fromIntegral (high - low)) 0
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) priorBss priorBody)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (all (\((_, _, old), new) -> B.length new == 4 * length old) (zip waitRuns runs) && not (B.null bank) && not (B.null tables)
      && B.length bank `mod` 4 == 0) "a wait run differs in length from the words it replaces"
  H.ensure (priorEnd <= waitBank && end <= Layout.imageLimit && atOffset parent priorEnd (fromIntegral (end - priorEnd)) == zeros priorEnd end)
    "the wait bank is not zero-backed above the parent body"
  occupied <- checked (witnessOccupied parent [(at, new) | (at, _, new) <- rows])
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) (R.Bss end end)
    (priorBody <> zeros priorEnd waitBank <> bank <> zeros (waitBank + fromIntegral (B.length bank)) waitTables <> tables))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [recordChange]
  calls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-waits-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= calls
    , "unit_start" .= waitBank, "unit_end" .= end, "body_sha256" .= sha bank, "tables_sha256" .= sha tables, "bss" .= [end, end]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral (B.length new)), "owned_sha256" .= sha new]
                | ((name, at, _), new) <- zip waitRuns runs]
    , "occupied" .= occupied
    , "changed_spans" .= map span' ([(Layout.imageBase, Layout.imageBase + Layout.headerBytes),
        (waitBank, waitBank + fromIntegral (B.length bank)), (waitTables, end)]
        ++ [(at, at + fromIntegral (B.length new)) | (at, _, new) <- rows]) ])]

-- | The K7b images the cyclic stage accepts: KD1's K7b owned and full stock twin, then (owned) K7b over the three K7a
-- controls, the K7b lost-boost and FIFO-only controls, and K7b over K5's short-arm control.
cyclicParents :: [String]
cyclicParents =
  [ "b0c99f6a6a57915f05bd709f698041f1afe35df187b5c8dc47a18a698676bf95"
  , "02ba38d61005972b903b82c4eefe3f68b546f1d33674d0828b192bed4ac02e08"
  , "fddd3885c44f213ed0d39981e0433f6b231e9d82c0c85902fc1a77cd8ad3044c"
  , "0ac642e46c0f0f6a3f0d23e5bbf1f147605765c6e117dfe38b90edc2ed9c338c"
  , "dc273fe53496c2b83b9a9a4450b681aa092c5ad0747c332da9d05b7d8470530f"
  , "8af85738f6f5a58698465f8415a5ce39e7359ed2e9bbaa5797a36d9139018af6"
  , "8c586a3e1ab7f0fb5c708fdae2e40af1b23f7aebbece49fafb55c00e728a5a1c"
  , "f40a7c06972e611e73d10af819a54dc9ae553a446a2575ea51f01af8c6278f12" ]

-- | The loader-A stock runs K8 replaces, with the digest of their bytes in the pinned 1.50 loader: configure through
-- stop, then create and delete.
cyclicRuns :: [(String, Word32, Int, String)]
cyclicRuns =
  [ ("cyclic", 0x4be3c, 0x450, "16611bebdb34e2634443a12ad709d5b6402827faaf0f7192dd85c64a87472561")
  , ("records", 0x4d818, 0xe4, "b260051020e91acf597b16c8863542518da6a3ec6442ef0d194ab3c0a7d207b4") ]

-- | A loader-A slice whose bodies are appended to the record at a bank base above the parent body: its stock runs,
-- bank base, and `xm1_trace_wire` counter page with its staged magic, which the build id follows.
data BankUnit = BankUnit
  { unitName :: String
  , unitRuns :: [(String, Word32, Int, String)]
  , unitBankStart :: Word32
  , unitPage :: Word32
  , unitPageMagic :: Word32
  , unitPageBytes :: Word32
  }

-- | K8: the K8 bank body's link base, after K7b's [0xb21000,0xb23000) and K7c's [0xb23000,0xb24000), and
-- `cyclic_progress`.
cyclicUnit :: BankUnit
cyclicUnit = BankUnit "cyclic" cyclicRuns 0xb24000 0xb20500 0x31505943 0x84

-- | K7c: loader A's task create `+0x0` through delete `+0x4` as branches, their bodies in K7c's bank slice, and
-- `task_record_progress`.
recordUnit :: BankUnit
recordUnit = BankUnit "records" [("records", 0x4d094, 0x214, "89e3ed8985cf511c1b63354096e9a93da2eecf063e61aab274b95e41a148aa23")]
  0xb23000 0xb20400 0x31505254 0x20

-- | K10: the line-120 doorbell and the dispatcher from save through the IRQ tail, its route stubs, and
-- `dispatch_progress`. The literal pool at 0x437fc links equal to stock's.
dispatchUnit :: BankUnit
dispatchUnit = BankUnit "dispatch"
  [ ("doorbell", 0x40b00, 0x24, "8edd45c1e358c6f82c93268353de4c7fbbef0bdb1fb401dbd3b067e32057bf47")
  , ("dispatcher", 0x43640, 0x19c, "562746765410c613f31dc10c578149d405dfd1ab002d4d8642f4bd82220769ab") ]
  0xb27000 0xb20a00 0x31505344 0x100

-- | K9: the loader-A stock runs it replaces, with the digest of their bytes in the pinned 1.50 loader (acquire and
-- release; find, insert, remove and reset; prepare; notify, requeue and rotate), its bank above the witness code
-- [0xb25000,0xb26000), and `scheduler_progress`.
schedulerUnit :: BankUnit
schedulerUnit = BankUnit "scheduler"
  [ ("lock", 0x439d8, 0x64, "cb0ed04d03ce8bf104df507df3367ca871c9ae40144e4df4d3ad1f71cd5e5b2b")
  , ("lists", 0x43c48, 0x1d0, "5653aaa2798a9448c6efe45ab8bee6cfb8cca92da677351c137bf913749a3c4b")
  , ("prepare", 0x43f70, 0x2c, "a1896fa2e6f01f65416938a6af09f75ae96b91cfd39b1119aa272f7212c2b203")
  , ("tail", 0x44018, 0x19c, "6d2a77dfa197d365954ce602ab5a5805d2b73f628dae2cd783cf4a7183b8f134") ]
  0xb26000 0xb20b00 0x31504353 0x50

-- | The unit's entries over their stock runs, its bodies appended to the record at its bank base, and the counter
-- page's magic and build id. The record body takes the parent's bytes up to the bank: its page heads and earlier bank
-- slices, zero elsewhere, and keeps the parent's bytes above the bank. The counter page lies inside the extended body, so the owned body carries its head and the
-- twin's body, otherwise the same, does not.
composeBankUnit :: BankUnit -> B.ByteString -> [B.ByteString] -> B.ByteString -> IO AppendStage
composeBankUnit unit parent runs bank = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      start = unitBankStart unit
      bankEnd = start + fromIntegral (B.length bank)
      end = max priorEnd bankEnd
      extents = zip (unitRuns unit) runs
      rows = [(at, atOffset parent at bytes, owned) | ((_, at, bytes, _), owned) <- extents]
      bss = if end <= priorBss then R.Bss priorBss priorBssEnd else R.Bss end end
      build = R.crc32 (U.putWord32 priorId <> bank <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      page = unitPage unit
  H.ensure (length runs == length (unitRuns unit) && all (\((_, at, bytes, digest), owned) ->
      B.length owned == bytes && sha (atOffset parent at bytes) == digest && owned /= atOffset parent at bytes) extents)
    ("a " ++ unitName unit ++ " run is not the stock loader's or its linked image differs in length")
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (build /= priorId && not (B.null bank) && bankEnd <= start + 0x1000
    && bankSliceClear parent priorEnd start [(page, page + unitPageBytes unit)]
    && B.all (== 0) (atOffset parent start (fromIntegral (B.length bank))))
    ("the " ++ unitName unit ++ " bank body or its counter page is not zero-backed above the parent body and its pages")
  let below = atOffset parent first (fromIntegral (start-first))
      pageAt = fromIntegral (page - first)
      pageHead = U.putWord32 (unitPageMagic unit) <> U.putWord32 build
      above = atOffset parent bankEnd (fromIntegral (end - bankEnd))
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss
    (B.take pageAt below <> pageHead <> B.drop (pageAt + 8) below <> bank <> above))
  twinRecord <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss (below <> bank <> above))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      twinChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length twinRecord), twinRecord)
      R.Bss bssStart bssEnd = bss
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [twinChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (start, bankEnd), (page, page + 8)]
        ++ [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= bankEnd, "body_sha256" .= sha bank, "bss" .= [bssStart, bssEnd]
    , "page" .= object ["start" .= page, "bytes" .= unitPageBytes unit, "magic" .= unitPageMagic unit, "build_id" .= build]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral bytes), "owned_sha256" .= sha owned']
                | ((name, at, bytes, _), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | Reads `PREFIX-<run>.bin` for each of the unit's runs and `PREFIX-bank.bin`, and writes `cold-<name>-sd.json`.
stageBankUnit :: BankUnit -> (FilePath -> B.ByteString -> IO Bool) -> FilePath -> FilePath -> FilePath -> IO ()
stageBankUnit unit admits bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, bytes, _) -> H.readRegular bytes (prefix ++ "-" ++ name ++ ".bin")) (unitRuns unit)
  bank <- H.readRegular 0x1000 (prefix ++ "-bank.bin")
  admitted <- admits bootPath parent
  H.ensure (admitted && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeBankUnit unit parent runs bank
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-" ++ unitName unit ++ "-sd.json", report)]

-- | The images the witness controls accept: KD1's test-terminal image (`witness-k-debug` over K5 usb-rows, then the
-- journal table).
witnessControlParents :: [String]
witnessControlParents =
  [ "fcc84a322c13b70e7788fb304574e827db5a9e580f81be87136110022ab3de23" ]

-- | A witness control over the panel call on gate input 2d's path (`panelCall`), which runs in task context on core 0.
-- `Withhold2d` returns 0 there without calling the driver. The fault controls put the shared panic's sequence there
-- (`Unit::Witness` in r0, `controlLine` in r1, `svc #SVC_IMMEDIATE`, `b .`). `HeldLock` first enters the image4
-- critical pair `0x7235d8`; `TimerStopped` first stores 0 to the tick timer's control word `0xfff91008`, as stock does
-- at `0x40c08`; `NestedFault` also puts a stock-form `svc #0x1010` at `faultPark`, where core 0 would park.
-- `RetiredUdf` calls `retiredFill`, a `udf` in a retired fill. `GuardFetch` calls `guardedFetch`, inside stock's
-- no-access plain-window guard. The core-1 controls call `core1Stub`, which makes the panel call and then submits a
-- target to core 1 through stock's `cpu_submit_call` `0x6b0aa8`: for `Core1Fault` `core1Site`, the shared panic in
-- loader B; for `Core1Prefetch` `guardedFetch`; for `Core1Data` `core1Site`, a load from `guardedFetch`.
-- `Core1PrefetchNoCopy` is `Core1Prefetch` with the core gate's core-1 arm a `b .` from its first word. `Core1LockAbort`
-- is `Core1Data` after core 1 has masked IRQs and taken the global lock with its IRQ tag `0x12`. `ParkLoop` parks
-- the panel call's task in `b .` there. `StackGuardTrip` replaces `cpu_stack_guard_tick`'s healthy-path `bne` at
-- `stackGuardBranch` with a `nop`, so its first run falls into the park the witness stage's thunk replaces.
-- `HandlerHang` stops core 0 in the line-56 handler: its first word `push {r11, lr}` at `line56Handler` becomes `b .`,
-- as C1TBuild's `core0-handler-hang`, and ticks nest above it. `TerminalOff` clears the test terminal's flag in
-- core 0's `FLAGS`, so the leaf enters its steady phase after W0. `Core1HoldsLock` has core 1 take the global lock,
-- masked, for `lockHoldLoops` and free it; `Core1KeepsLock` never frees it. `StepNoFetch` puts a no-access MPU region of
-- core 1 over the step's bank page before the armed step's branch into it.
data WitnessControl = Withhold2d | HeldLock | NestedFault | TimerStopped | RetiredUdf | GuardFetch | Core1Fault
  | Core1Prefetch | Core1PrefetchNoCopy | Core1Data | Core1LockAbort | ParkLoop | StackGuardTrip | HandlerHang | TerminalOff
  | Core1HoldsLock | Core1KeepsLock | StepNoFetch
  -- On an image with KD3a: a core stops and comes back.
  | Core0Pause | SchedulerLockPause | Core1Pause
  -- On an image with KD3a: core 1's standby, and a tag and a slot that are not its tick's.
  | Core1Standby | Core1WrongTag
  -- One of core 1's MPU registers differs from what its leaf expects.
  | Core1Region
  -- On an image with KD3a: core 1 never enables its tick; with KD3b: a doorbell over each of its ticks.
  | Core1NoTick | NestedDoorbell
  -- On an image with KD4a, core 1's owned interrupt control. From one call on: `LeaveOpen` leaves without the store to
  -- `+0x200`, `LeaveHang` stops there and `LeaveFault` is undefined there, `EnterRefused` finds no handler and `DoorbellKept`
  -- clears no pending doorbell.
  | LeaveOpen | LeaveHang | LeaveFault | EnterRefused | DoorbellKept
  -- On an image with KD4b, the first two in core 0's.
  | PrimaryLeaveOpen | PrimaryLeaveHang
  deriving (Eq, Enum, Bounded)

witnessControlName :: WitnessControl -> String
witnessControlName Withhold2d = "withhold-2d"
witnessControlName HeldLock = "held-lock"
witnessControlName NestedFault = "nested-fault"
witnessControlName TimerStopped = "timer-stopped"
witnessControlName RetiredUdf = "udf"
witnessControlName GuardFetch = "prefetch-abort"
witnessControlName Core1Fault = "core1-fault"
witnessControlName Core1Prefetch = "core1-prefetch-abort"
witnessControlName Core1PrefetchNoCopy = "core1-prefetch-no-copy"
witnessControlName Core1Data = "core1-data-abort"
witnessControlName Core1LockAbort = "core1-lock-abort"
witnessControlName ParkLoop = "park-loop"
witnessControlName StackGuardTrip = "stack-guard"
witnessControlName HandlerHang = "handler-hang"
witnessControlName TerminalOff = "terminal-off"
witnessControlName Core1HoldsLock = "core1-holds-lock"
witnessControlName Core1KeepsLock = "core1-keeps-lock"
witnessControlName StepNoFetch = "step-no-fetch"
witnessControlName Core0Pause = "core0-pause"
witnessControlName SchedulerLockPause = "b-lock-pause"
witnessControlName Core1Pause = "core1-pause"
witnessControlName Core1Standby = "core1-standby"
witnessControlName Core1WrongTag = "core1-wrong-tag"
witnessControlName Core1Region = "core1-region"
witnessControlName Core1NoTick = "core1-no-tick"
witnessControlName NestedDoorbell = "nested-doorbell"
witnessControlName LeaveOpen = "irq-leave-open"
witnessControlName LeaveHang = "irq-leave-hang"
witnessControlName LeaveFault = "irq-leave-fault"
witnessControlName EnterRefused = "irq-enter-refused"
witnessControlName DoorbellKept = "irq-doorbell-kept"
witnessControlName PrimaryLeaveOpen = "irq-a-leave-open"
witnessControlName PrimaryLeaveHang = "irq-a-leave-hang"

-- | Panic lines of `Unit::Witness` after `witness_line::TEST_TERMINAL`.
controlLine :: WitnessControl -> Word32
controlLine Withhold2d = 0
controlLine HeldLock = 2
controlLine NestedFault = 3
controlLine TimerStopped = 4
controlLine RetiredUdf = 5
controlLine GuardFetch = 6
controlLine Core1Fault = 7
controlLine Core1Prefetch = 0
controlLine Core1PrefetchNoCopy = 0
controlLine Core1Data = 0
controlLine Core1LockAbort = 0
controlLine ParkLoop = 0
controlLine StackGuardTrip = 0
controlLine HandlerHang = 0
controlLine TerminalOff = 0
controlLine Core1HoldsLock = 0
controlLine Core1KeepsLock = 0
controlLine StepNoFetch = 0
controlLine Core0Pause = 8
controlLine SchedulerLockPause = 9
controlLine Core1Pause = 0
controlLine Core1Standby = 0
controlLine Core1WrongTag = 0
controlLine Core1Region = 10
controlLine Core1NoTick = 0
controlLine NestedDoorbell = 0
controlLine LeaveOpen = 0
controlLine LeaveHang = 0
controlLine LeaveFault = 0
controlLine EnterRefused = 0
controlLine DoorbellKept = 0
controlLine PrimaryLeaveOpen = 0
controlLine PrimaryLeaveHang = 0

-- | Core 0's `HALF_BIT` the control sets: 1 tick for the timer-driven fault controls, so W2's three cycles fit
-- observe-native-run's 30 s. `TimerStopped` keeps the parent's: with the timer stopped a half-bit is `HALF_BIT`
-- times `STALL_POLLS` polls, about 1.6 M instructions a tick, near one store-log window at 1 tick.
controlHalfBit :: WitnessControl -> Maybe Word32
controlHalfBit Withhold2d = Nothing
controlHalfBit TimerStopped = Nothing
controlHalfBit TerminalOff = Nothing
controlHalfBit _ = Just 1

-- | Core 0's block words `(offset, value)` the control sets in `parent`'s record: `HALF_BIT` (`+0x08`) from
-- `controlHalfBit`, for `TerminalOff` `FLAGS` (`+0x0c`) without `flag::TRIGGER` (4), and for `NestedFault` the bank
-- word at `faultPark`.
controlBlockWords :: WitnessControl -> B.ByteString -> [(Word32, Word32)]
controlBlockWords TerminalOff parent = [(0x0c, U.word32At parent (fromIntegral witnessBlock + 0x0c) .&. complement 4)]
controlBlockWords control _ = [(0x08, half) | Just half <- [controlHalfBit control]]
  ++ [(faultPark - witnessBlock, 0xef001010) | control == NestedFault]
  ++ [(settledRegion3 - witnessBlock, 0x030c0015) | control == Core1Region]

-- | `blx r3`, then the stock words after it up to `0x6d3134`.
panelCall :: Word32
panelCall = 0x6d3114
panelWords :: [Word32]
panelWords = [0xe12fff33, 0xe30b3d58, 0xe3403096, 0xe5933008, 0xe3a02000, 0xe5832004, 0xe30b3d58, 0xe3403096]

-- | `xm1_witness_fault_a`'s `cpsid if`, after W2 returns.
faultPark, faultParkWord :: Word32
faultPark = 0xb2502c
faultParkWord = 0xf10c00c0

-- | `regions::SETTLED`'s second word for region 3, DRSR with DRACR from bit 16.
settledRegion3, settledRegion3Word :: Word32
settledRegion3 = 0xb2b8a0
settledRegion3Word = 0x030c0017

-- | A word of K2's retired ring run `[0x48edc,0x4a9bc)` in loader A (`cold-queues-sd.json`).
retiredFill :: Word32
retiredFill = 0x48ee0

-- | Image 4 guards the plain-image window of the table descriptor at `guardDescriptor` (`0x1100000`, `0x360000`) with
-- no-access MPU regions 5-7 (`0x73bcdc`, `0x61c700`). `guardedFetch` lies in the window after its last extent, where
-- the prefetch handler `0x61c73c` finds no extent row (`0x73bfec`) and enters the dispatcher with kind 3.
guardDescriptor, guardedFetch :: Word32
guardDescriptor = 0x61c1a4
guardedFetch = 0x1450000

-- | Trap-fill words of `witnessRetiredRuns`: K2's "blocks" after `stackGuardThunk`'s run, and K1's domain-B timer
-- extent.
core1Stub, core1LockSite, core1Site :: Word32
core1Stub = 0x4b484
core1LockSite = 0x4b4b0
core1Site = 0xd4c48

-- | The lock controls' core-1 code, in the same run after the held-loop code. The loop runs 2 instructions, about 2.5 s
-- at the emulator's 24 instructions a tick.
lockSite, lockHoldLoops :: Word32
lockSite = 0x4b5e0
lockHoldLoops = 360000000

-- | The step gate's branch into the bank, and its target (`replacement/witness/witness-spin.ld`).
stepBranch, stepBank :: Word32
stepBranch = 0x4b514
stepBank = 0xb280f4

-- | `cpu_stack_guard_tick`'s `bne 0x69cc40` after `cmn r0, #64`, taken on the healthy path.
stackGuardBranch, stackGuardBne :: Word32
stackGuardBranch = 0x69cc34
stackGuardBne = 0x1a000001

-- | The line-56 handler and its first word.
line56Handler, line56Push :: Word32
line56Handler = 0x73c484
line56Push = 0xe92d4800

controlPatches :: WitnessControl -> Either String [(Word32, [Word32], [Word32])]
controlPatches control = case control of
  Withhold2d -> Right [panel [0xe3a00000]]
  HeldLock -> do
    enter <- branch Call panelCall 0x7235d8
    Right [panel (enter : panic)]
  NestedFault -> Right [panel panic]
  TimerStopped -> Right [panel ([0xe3012008, 0xe34f2ff9, 0xe3a03000, 0xe5823000] ++ panic)]
  RetiredUdf -> do
    call <- branch Call panelCall retiredFill
    Right [panel [call]]
  GuardFetch -> do
    call <- branch Call panelCall guardedFetch
    Right [panel [call]]
  Core1Fault -> (placed core1Site panic :) <$> submitted core1Site
  Core1Prefetch -> submitted guardedFetch
  Core1PrefetchNoCopy -> ((coreGate + Placement.coreGateArm, [0xe30fc0dc], [0xeafffffe]) :) <$> submitted guardedFetch
  Core1Data -> (placed core1Site guardedLoad :) <$> submitted core1Site
  Core1LockAbort -> do
    -- cpsid i; 1: movw/movt r0, 0x400c0804; mov r1, #0x12; bl 0x427d4; cmp r0, #0; bne 1b
    take' <- branch Call (core1LockSite + 16) 0x427d4
    let lock = [0xf10c0080, movw 0 0x400c0804, movt 0 0x400c0804, 0xe3a01012, take', 0xe3500000, 0x1afffff9]
    (placed core1LockSite (lock ++ guardedLoad) :) <$> submitted core1LockSite
  ParkLoop -> Right [panel [0xeafffffe]]
  StackGuardTrip -> Right [(stackGuardBranch, [stackGuardBne], [0xe320f000])]
  HandlerHang -> Right [(line56Handler, [line56Push], [0xeafffffe])]
  TerminalOff -> Right []
  Core1HoldsLock -> (placed lockSite (takeLock ++ [movw 1 lockHoldLoops, movt 1 lockHoldLoops, 0xe2511001, 0x1afffffd] ++ freeLock) :)
    <$> submitted lockSite
  Core1KeepsLock -> (placed lockSite (takeLock ++ [0xeafffffe]) :) <$> submitted lockSite
  StepNoFetch -> do
    into <- branch Jump stepBranch stepBank
    away <- branch Jump stepBranch lockSite
    let code = [0xe3a00005, 0xee060f12, movw 0 (stepBank .&. 0xfffff000), movt 0 stepBank, 0xee060f11  -- RGNR 5, DRBAR
          , 0xe3a00017, 0xee060f51, 0xe3a00a01, 0xee060f91, 0xf57ff04f, 0xf57ff06f]  -- DRSR 4 KiB, DRACR XN, dsb, isb
    back <- branch Jump (lockSite + 4 * fromIntegral (length code)) stepBank
    Right [(stepBranch, [into], [away]), placed lockSite (code ++ [back])]
  -- Core 0 masks for 3 s, which core 1's leaf reports after 2 s; ticks for 1 s; then panics.
  Core0Pause -> do
    enter <- branch Call panelCall lockSite
    Right [panel [enter], placed lockSite (mask ++ hold 3 ++ unmask ++ hold 1 ++ panic)]
  -- The same with domain B's scheduler lock held for 7 s, a whole frame of core 1's acquire.
  SchedulerLockPause -> do
    enter <- branch Call panelCall lockSite
    Right [panel [enter], placed lockSite (mask ++ [movw 0 schedulerLock, movt 0 schedulerLock, 0xe5800000, 0xf57ff05f] ++ hold 7
      ++ [0xf57ff05f, 0xe3a01000, 0xe5801000] ++ unmask ++ hold 1 ++ panic)]
  -- Core 1 masks for 7 s: the watch's 2.5 s and a whole frame.
  Core1Pause -> (placed lockSite (mask ++ hold 7 ++ unmask ++ [0xe12fff1e]) :) <$> submitted lockSite
  -- Task 93's notification puts core 1 in its standby `wfi`, which any doorbell ends. Core 0 gives it 20 ms, masks for 3 s,
  -- which core 1's leaf would report, and ticks for 4 s.
  Core1Standby -> do
    enter <- branch Call panelCall lockSite
    let sleep = [0xe92d4010, 0xe12fff33, 0xe1a04000, 0xe3a0005d, 0xe3a01001]  -- push {r4, lr}; blx r3; mov r4, r0
    notify <- branch Call (lockSite + 4 * fromIntegral (length sleep)) 0x724558
    Right [panel [enter], placed lockSite (sleep ++ [notify] ++ loops 2880000 ++ mask ++ hold 3 ++ unmask ++ hold 4
      ++ [0xe1a00004, 0xe8bd8010])]
  -- Core 1's leaf expects another size of region 3 (`regions::SETTLED`): FujiMod stops at a guest's write of a region register
  -- on core 1. `controlBlockWords` has the word. Then as `Core0Pause`, so that core 1 sends its status word.
  Core1Region -> controlPatches Core0Pause
  -- Around core 1's leaf, masked: the global lock reads 0x13 and the tick's active slot names line 99.
  Core1WrongTag -> do
    old <- branch Jump 0xd0b58 RootImage.core1Stub
    away <- branch Jump 0xd0b58 lockSite
    let words' tag line = [movw 1 0x400c0804, movt 1 0x400c0804, 0xe3a02000 .|. tag, 0xe5812000
          , movw 1 0x400e44cc, movt 1 0x400e44cc, 0xe3a02000 .|. line, 0xe5812000]
        -- mrs r12, cpsr; cpsid i; push {r12}, then add lr, pc, #4; push {r11, lr}; b ROOT1's stub.
        before = [0xe10fc000, 0xf10c0080, 0xe52dc004] ++ words' 0x13 99 ++ [0xe28fe004, 0xe92d4800]
    gate <- branch Jump (lockSite + 4 * fromIntegral (length before)) RootImage.core1Stub
    -- pop {r12}; msr cpsr_c, r12; pop {r11, pc}
    Right [(0xd0b58, [old], [away]), placed lockSite (before ++ [gate] ++ words' 0x12 32 ++ [0xe49dc004, 0xe121f00c, 0xe8bd8800])]
  -- The slot enable of line 32 at core 1's tick start.
  Core1NoTick -> do
    enable <- branch Call 0xd0c4c 0xd1108
    Right [(0xd0c4c, [enable], [0xe320f000])]
  -- Core 1's tick callback raises line 120 on its own bank before it asks for the core: r0 = 0xfffb40cc; str 1 << 24; dsb.
  NestedDoorbell -> do
    identity <- branch Call 0xd0b3c 0xd27b8
    raise <- branch Call 0xd0b3c interruptSite
    let code = [movw 0 0xfffb40cc, movt 0 0xfffb40cc, 0xe3a01401, 0xe5801000, 0xf57ff04f]
    back <- branch Jump (interruptSite + 4 * fromIntegral (length code)) 0xd27b8
    Right [(0xd0b3c, [identity], [raise]), placed interruptSite (code ++ [back])]
  -- r2 is 0 and r0 the bank; r3 and the flags are free. strne; beq .; or bne over udf.
  LeaveOpen -> atLeave leftOpen
  LeaveHang -> atLeave hung
  LeaveFault -> atLeave [0x1a000000, 0xe7f0def0, 0xe5802200]
  -- ldr r0, [r12, #0x200] first; r1 is free. moveq r0, #0.
  PrimaryLeaveOpen -> atPrimaryLeave leftOpen
  PrimaryLeaveHang -> atPrimaryLeave hung
  EnterRefused -> patched interruptSite 0xd30cc 0xe59c0200 ([0xe59c0200] ++ counted 1 0x40b24f80 ++ [0xe3510ffa, 0x03a00000])
  -- r2 is the bit and r0, r1 its address; lr is saved. strlo.
  DoorbellKept -> patched interruptSite 0xd9884 0xe7802101 (counted 14 0x40b24f94 ++ [0xe35e0064, 0x37802101])
  where
    -- Trap fill of loader B behind KD4a's bodies.
    interruptSite = 0xd99b0
    atLeave code = patched interruptSite 0xd32a4 0xe5802200 (counted 3 0x40b24f84 ++ [0xe3530ffa] ++ code)
    -- Loader A's leave, and trap fill behind KD4b's bodies.
    atPrimaryLeave code = patched 0x499f0 0x432ac 0xe5802200 (counted 3 0x40b20f44 ++ [0xe3530ffa] ++ code)
    leftOpen = [0x15802200]
    hung = [0x0afffffe, 0xe5802200]
    -- One of `interrupt_progress`' counts of core 1 in the register: movw, movt, ldr.
    counted rd at = [movw rd at, movt rd at, 0xe5900000 .|. rd `shiftL` 16 .|. rd `shiftL` 12]
    -- The word at the site becomes a branch to the code at @fill@, which goes on behind the site.
    patched fill site old code = do
      away <- branch Jump site fill
      back <- branch Jump (fill + 4 * fromIntegral (length code)) (site + 4)
      Right [(site, [old], [away]), placed fill (code ++ [back])]
    schedulerLock = 0x400e4580
    -- mrs r3, cpsr; cpsid i
    mask = [0xe10f3000, 0xf10c0080]
    -- msr cpsr_c, r3
    unmask = [0xe121f003]
    -- movw/movt r1; 1: subs r1, r1, #1; bne 1b, at the emulator's 288,000,000 instructions a second.
    hold seconds = loops (seconds * 144000000)
    loops count = [movw 1 count, movt 1 count, 0xe2511001, 0x1afffffd]
    -- `Unit::Witness`, and `svc #xm1_witness_panic::SVC_IMMEDIATE`.
    panic = [0xe3a0000f, 0xe3a01000 .|. controlLine control, 0xef57544e, 0xeafffffe]
    -- mrs r3, cpsr; cpsid i; r0 = 0x400c0804; 1: ldrex r1, [r0]; cmp r1, #0; bne 1b; mov r1, #0x12; strex r2, r1, [r0];
    -- cmp r2, #0; bne 1b; dmb
    takeLock = [0xe10f3000, 0xf10c0080, movw 0 0x400c0804, movt 0 0x400c0804, 0xe1901f9f, 0xe3510000, 0x1afffffc,
      0xe3a01012, 0xe1802f91, 0xe3520000, 0x1afffff8, 0xf57ff05f]
    -- dmb; mov r2, #0; str r2, [r0]; msr cpsr_c, r3; bx lr
    freeLock = [0xf57ff05f, 0xe3a02000, 0xe5802000, 0xe121f003, 0xe12fff1e]
    panel new = (panelCall, take (length new) panelWords, new)
    placed at new = (at, map (const trapFill) new, new)
    -- movw/movt r0, guardedFetch; ldr r0, [r0]; b .
    guardedLoad = [movw 0 guardedFetch, movt 0 guardedFetch, 0xe5900000, 0xeafffffe]
    submitted target = do
      call <- branch Call panelCall core1Stub
      submit <- branch Call (core1Stub + 32) 0x6b0aa8
      -- push {r4, lr}; blx r3; mov r4, r0; cpu_submit_call(1, target, sp, 8); mov r0, r4; pop {r4, pc}
      Right [panel [call], placed core1Stub [0xe92d4010, 0xe12fff33, 0xe1a04000, 0xe3a00001, movw 1 target, movt 1 target,
        0xe1a0200d, 0xe3a03008, submit, 0xe1a00004, 0xe8bd8010]]
    movw rd value = 0xe3000000 .|. (value .&. 0xf000) `shiftL` 4 .|. rd `shiftL` 12 .|. value .&. 0xfff
    movt rd value = movw rd (value `shiftR` 16) .|. 0x400000

-- | The parent's record with the words at `offsets` from core 0's block replaced and a new build id.
recordWithBlockWords :: B.ByteString -> [(Word32, Word32)] -> IO B.ByteString
recordWithBlockWords parent block = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      end = Layout.imageBase + U.word32At header 8
      priorId = U.word32At header 16
      bss = R.Bss (U.word32At header 20) (U.word32At header 24)
      body = atOffset parent first (fromIntegral (end - first))
      build = R.crc32 (B.concat (map U.putWord32 (priorId : concat [[offset, value] | (offset, value) <- block])))
      set bytes (offset, value) =
        let at = fromIntegral (witnessBlock + offset - first) in B.take at bytes <> U.putWord32 value <> B.drop (at + 4) bytes
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first end) bss body)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior) && all (\(offset, _) -> witnessBlock + offset + 4 <= end) block
      && U.word32At parent (fromIntegral witnessBlock) == witnessMagic && build /= priorId)
    "parent record differs from its CRC or bounds, or lacks the witness block"
  checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss (foldl set body block))

-- | Stages `control` over an admitted image. There is no stock-role twin.
stageWitnessControl :: String -> FilePath -> FilePath -> IO ()
stageWitnessControl name bootPath sysPath = do
  control <- maybe (H.failH ("unknown witness control " ++ name)) pure
    (lookup name [(witnessControlName c, c) | c <- [minBound .. maxBound]])
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  role <- if sha parent `elem` witnessControlParents then pure LifecycleOwned else kd2Role bootPath parent
  H.ensure (role == LifecycleOwned) "a witness control runs over an owned image"
  H.ensure (control /= RetiredUdf || U.word32At parent (fromIntegral retiredFill) == trapFill)
    "the parent's retired fill word is not the trap fill"
  H.ensure (control /= GuardFetch
      || map (U.word32At parent . fromIntegral) [guardDescriptor + 4, guardDescriptor + 8] == [0x1100000, 0x360000])
    "the parent's guard descriptor is not the plain-image window"
  H.ensure (control /= NestedFault || U.word32At parent (fromIntegral faultPark) == faultParkWord)
    "the parent's W2 entry does not park at its linked address"
  H.ensure (control /= Core1Region || U.word32At parent (fromIntegral settledRegion3) == settledRegion3Word)
    "the parent's region table is not at its linked address"
  patches <- checked (controlPatches control)
  let words32 = B.concat . map U.putWord32
  occupied <- checked (witnessOccupied parent [(at, words32 new) | (at, _, new) <- patches, at `notElem` [coreGate + Placement.coreGateArm, stepBranch]])
  records <- traverse (recordWithBlockWords parent) [block | block@(_ : _) <- [controlBlockWords control parent]]
  let
      codeChanges = [(at, words32 old, words32 new) | (at, old, new) <- patches]
      recordChanges = [(Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record) | record <- records]
  owned <- composeChanges parent (recordChanges ++ codeChanges)
  _ <- checked (Charger.prove owned)
  writeColdStage bootPath sys owned [("cold-witness-control-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "control" .= name, "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= U.word32At owned (fromIntegral Layout.imageBase + 16)
    , "half_bit" .= U.word32At owned (fromIntegral witnessBlock + 8)
    , "flags" .= U.word32At owned (fromIntegral witnessBlock + 0x0c)
    , "patches" .= [object ["pc" .= at, "stock" .= old, "owned" .= new] | (at, old, new) <- patches]
    , "occupied" .= occupied ])]

-- | A stage manifest as the journal table stage reads it: its FFBOOT, parent and stock-role digests, its counter page
-- (start, bytes, magic, 0 for a page with no staged magic) and the file service ELF it names.
data StageManifest = StageManifest
  { manifestFfboot, manifestParent :: String, manifestStockRole :: Maybe String
  , manifestPages :: [(Word32, Word32, Word32)], manifestElf :: Maybe String }

instance FromJSON StageManifest where
  parseJSON = withObject "stage manifest" $ \o -> do
    let page = withObject "page" (\p -> (,,) <$> p .: "start" <*> p .: "bytes" <*> (fromMaybe 0 <$> p .:? "magic"))
    one <- o .:? "page" >>= traverse page
    several <- o .:? "pages" >>= traverse (mapM page)
    StageManifest <$> o .: "ffboot_sha256" <*> o .: "parent_ffboot_sha256" <*> o .:? "stock_role_ffboot_sha256"
      <*> pure (maybe [] pure one ++ fromMaybe [] several) <*> o .:? "elf_sha256"

-- | The table alone, the table with the stock exception words after the pages, and the control tables: a row outside
-- every window, a row that takes the rows 4 bytes past the state block, or the exception words in place of K6's page.
data TableControl = TableOnly | WithExceptionWords | OutsideRowControl | OverBudgetControl | ExceptionWordsControl

-- | Writes the startup journal's row table for the counter pages @manifests@ name. The manifests chain by parent
-- digest from the one naming @parent@ as its FFBOOT or stock-role FFBOOT; one names @elf@, the file service the parent
-- holds, whose symbols give the table's place, the copier's windows and the rows' space. An owned parent holds each
-- page's magic and a stock-role parent none. The record takes a new build id; owned and twin carry the same table.
composeColdJournalTable :: TableControl -> B.ByteString -> B.ByteString -> [(String, StageManifest)] -> IO AppendStage
composeColdJournalTable control parent elf named = do
  let manifests = map snd named
      digest = sha parent
  first' <- case [m | m <- manifests, manifestFfboot m == digest || manifestStockRole m == Just digest] of
    [m] -> pure m
    _ -> H.failH "no one manifest names the parent FFBOOT"
  let chain m = m : maybe [] chain (find ((== manifestParent m) . manifestFfboot) manifests)
      owned' = manifestFfboot first' == digest
  H.ensure (length (chain first') == length manifests) "the manifests do not chain from the parent"
  H.ensure (any ((== Just (sha elf)) . manifestElf) manifests) "no manifest names the file service ELF"
  whole <- checked (FS.bindColdFileService elf >>= FS.selectFileServiceCut FS.WholeFileServiceJournal)
  H.ensure (holdsFileService parent whole) "the parent bank does not hold this file service link"
  declared <- checked (FS.bindJournalRows elf)
  pages <- forM (concatMap manifestPages manifests) $ \(start, bytes, magic) -> do
    page <- case [p | p <- Table.currentGroups, Table.pageBytes p /= 0, Table.pageStart p == start, Table.pageBytes p == bytes, Table.pageMagic p == magic] of
      [p] -> pure p
      _ -> H.failH "a manifest's counter page is not in the journal table catalog"
    H.ensure (magic == 0 || atOffset parent start 4 == U.putWord32 (if owned' then magic else 0))
      "a manifest's counter page magic does not read back in the parent"
    pure page
  let layout = Table.RowLayout (FS.rowsTable declared) (FS.rowsFirstRow declared) (FS.rowsTableEnd declared)
        (FS.rowsSlotStart declared) (FS.rowsSlotEnd declared) (FS.rowsWindows declared)
      tableAt = FS.rowsTable declared
  plain <- checked (Table.buildTable layout pages [])
  let (plainUsed, space) = Table.rowsBudget layout (Table.tableRows plain)
      groups = case control of
        WithExceptionWords -> pages ++ [Table.exceptionWords]
        ExceptionWordsControl -> [p | p <- pages, Table.pageName p /= "own_first"] ++ [Table.exceptionWords]
        _ -> pages
      controls = case control of
        OutsideRowControl -> [Table.Row (FS.spanAddress (FS.coldBody whole)) 4]
        OverBudgetControl -> [Table.Row (Table.uncached .|. tableAt) (space - plainUsed + 4)]
        _ -> []
  table <- checked (Table.buildTable layout groups controls)
  let bytes = Table.tableBytes table
      tableEnd = tableAt + fromIntegral (B.length bytes)
      header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      inBody = tableAt < priorEnd
      priorBody = atOffset parent first (fromIntegral (priorEnd - first))
      body = if inBody
        then B.take (fromIntegral (tableAt - first)) priorBody <> bytes <> B.drop (fromIntegral (tableEnd - first)) priorBody
        else priorBody
      build = R.crc32 (U.putWord32 priorId <> U.putWord32 tableAt <> bytes)
      (used, _) = Table.rowsBudget layout (Table.tableRows table)
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd) priorBody)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "parent record differs from its CRC or bounds"
  H.ensure (tableAt > first && (not inBody || tableEnd <= priorEnd) && (tableEnd <= priorBss || priorBssEnd <= tableAt)
    && B.all (== 0) (atOffset parent tableAt (fromIntegral (FS.rowsTableEnd declared - tableAt))) && build /= priorId)
    "the journal table page is not zero-backed outside the record's BSS"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd) body)
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
      tableChange = (tableAt, atOffset parent tableAt (B.length bytes), bytes)
  staged <- composeChanges parent (recordChange : [tableChange | not inBody])
  calls <- checked (Charger.prove staged)
  let changed = [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (tableAt, tableEnd)]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset staged a (fromIntegral (b-a)))]
  pure (AppendStage staged staged (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= digest
    , "ffboot_sha256" .= sha staged, "stock_role_ffboot_sha256" .= sha staged, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= calls
    , "parent_role" .= (if owned' then "owned" else "stock-role" :: String)
    , "manifests" .= [object ["sha256" .= file, "ffboot_sha256" .= manifestFfboot m] | (file, m) <- named]
    , "file_service_elf_sha256" .= sha elf
    , "journal_table" .= object
        [ "start" .= tableAt, "bytes" .= B.length bytes, "group_word" .= Table.tableGroups table
        , "pages" .= [Table.pageName p | p <- Table.currentGroups, Table.pageName p `elem` map Table.pageName groups]
        , "rows" .= [object ["address" .= address, "length" .= len] | Table.Row address len <- Table.tableRows table]
        , "control_rows" .= length controls, "row_bytes" .= used, "row_space" .= space
        , "windows" .= [[low, high] | (low, high) <- FS.rowsWindows declared] ]
    , "changed_spans" .= map span' changed ]))

stageColdJournalTable :: TableControl -> FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
stageColdJournalTable control bootPath sysPath elfPath manifestPaths = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  elf <- H.readRegular 0x800000 elfPath
  named <- forM manifestPaths $ \path -> do
    bytes <- H.readRegular 0x100000 path
    manifest <- either H.failH pure (eitherDecodeStrict' bytes)
    pure (sha bytes, manifest)
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  AppendStage owned twin report <- composeColdJournalTable control parent elf named
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-journal-table-sd.json", report)]

-- | The K8 images the Core1Regions stage accepts (owned): KD1's K8, which the no-sample control also takes, then K8
-- over the three K7a controls, the K7b lost-boost and FIFO-only controls and K5's short-arm control, then K8's
-- lost-expiry and left-stopped controls.
core1RegionsParents :: [String]
core1RegionsParents =
  [ "a577d321b8628bbb846dc5313a9c14496913a337d83c53f4d72e7e913aab8e8d"
  , "7c6e4dc40399d8907fe6d7e6f17631cae35bfb17ae19b32c80634406b61980d0"
  , "848406e2deed4ff6e46adc37c1342b8170d7ad287222f81b9db963131efb8231"
  , "090dcfb32be8d2a018e0a553d570b5d534abb73bbd654c76be560dc998a2f87e"
  , "18ff552f6e0e2bd0df594a01c0bbf774bc5ebb5a730a9df8affe6d759b1e5812"
  , "6d9817f9311f1cb78faa6479326894a208002266902a43b43102c7b8c798a534"
  , "16c2c70f8323fb750eebc4b0e1dd051b710dee51e5c4518e58af8091e3ec1481"
  , "fddb793167619a3e94cea4fc175f33712e4d3e1cde5f28e85db29403369d5384"
  , "7eeca43db66b7c5f422906bd2f7c23e11797095d0131f904facb343d5bc7791e" ]

-- | The loader-A runs the Core1Regions passenger replaces, with the bytes they hold in a K7a parent: K6's
-- `xm1_k6_core_index` first word `movne r0, #1`, and K2's retired `udf` fill after the data-queue send veneer.
core1RegionsRuns :: [(String, Word32, B.ByteString)]
core1RegionsRuns =
  [ ("hook", 0x411d0, U.putWord32 0x13a00001)
  , ("passenger", 0x48ffc, B.concat (replicate (0x30c `div` 4) (U.putWord32 0xe7f000f0))) ]

-- | `xm1_trace_wire::core1_regions` `[BASE, BASE + BYTES)`, which core 1 writes in the owned role.
core1RegionsPage, core1RegionsPageBytes :: Word32
core1RegionsPage = 0xa5afc0
core1RegionsPageBytes = 0x130

-- | Core1Regions: the hook word and the passenger over their K7a runs and the record's build id. The record body is
-- the parent's. The twin carries the record change alone.
composeColdCore1Regions :: B.ByteString -> [B.ByteString] -> IO AppendStage
composeColdCore1Regions parent runs = do
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = U.word32At header 20
      priorBssEnd = U.word32At header 24
      priorId = U.word32At header 16
      extents = zip core1RegionsRuns runs
      rows = [(at, atOffset parent at (B.length stock), owned) | ((_, at, stock), owned) <- extents]
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (length runs == length core1RegionsRuns && all (\((_, at, stock), owned) ->
      B.length owned == B.length stock && atOffset parent at (B.length stock) == stock && owned /= stock) extents)
    "a Core1Regions run is not the K7a parent's or its linked image differs in length"
  H.ensure (B.all (== 0) (atOffset parent core1RegionsPage (fromIntegral core1RegionsPageBytes)))
    "the core-1 regions page is not zero in the parent"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior) && build /= priorId) "parent record differs from its CRC or bounds"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) (R.Bss priorBss priorBssEnd)
    (atOffset parent first (fromIntegral (priorEnd-first))))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = (Layout.imageBase, Layout.imageBase + Layout.headerBytes) : [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "page" .= object ["start" .= core1RegionsPage, "bytes" .= core1RegionsPageBytes]
    , "runs" .= [object ["name" .= name, "start" .= at, "end" .= (at + fromIntegral (B.length stock)), "owned_sha256" .= sha owned']
                | ((name, at, stock), owned') <- extents]
    , "changed_spans" .= map span' changed ]))

-- | A full stock twin's record with the build id an owned-only stage gave its owned parent. The twin's record must
-- carry the owned parent's prior build id; its body and bounds stay.
retagTwin :: Word32 -> Word32 -> B.ByteString -> IO B.ByteString
retagTwin priorId build twin = do
  let header = atOffset twin Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      end = Layout.imageBase + U.word32At header 8
      bss = R.Bss (U.word32At header 20) (U.word32At header 24)
      body = atOffset twin first (fromIntegral (end - first))
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first end) bss body)
  H.ensure (prior == atOffset twin Layout.imageBase (B.length prior)) "the twin's record differs from its CRC, bounds or prior build id"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) bss body)
  composeChanges twin [(Layout.imageBase, atOffset twin Layout.imageBase (B.length record), record)]

-- | Writes `stock-role-ffboot.bin`: with a full stock twin of the parent, that twin retagged with the owned build id;
-- without one, @recordOnly@. Returns the report fields naming it.
writeStageTwin :: B.ByteString -> Maybe FilePath -> Word32 -> Word32 -> B.ByteString -> IO [Pair]
writeStageTwin parent twinPath priorId build recordOnly = do
  work <- getEnv "XM1_RUN_WORK"
  case twinPath of
    Nothing -> do
      B.writeFile (work </> "stock-role-ffboot.bin") recordOnly
      pure []
    Just path -> do
      twin <- H.readRegular 0x2000000 path
      H.ensure (B.length twin == B.length parent) "the twin and the parent differ in length"
      retagged <- retagTwin priorId build twin
      _ <- checked (Charger.prove retagged)
      B.writeFile (work </> "stock-role-ffboot.bin") retagged
      B.writeFile (work </> "record-only-ffboot.bin") recordOnly
      pure [ "twin_parent_ffboot_sha256" .= sha twin, "stock_role_ffboot_sha256" .= sha retagged
           , "record_only_ffboot_sha256" .= sha recordOnly ]

-- | Reads `PREFIX-<run>.bin` for each `core1RegionsRuns` entry.
stageColdCore1Regions :: FilePath -> FilePath -> FilePath -> Maybe FilePath -> IO ()
stageColdCore1Regions bootPath sysPath prefix twinPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  runs <- mapM (\(name, _, stock) -> H.readRegular (B.length stock) (prefix ++ "-" ++ name ++ ".bin")) core1RegionsRuns
  H.ensure (sha parent `elem` core1RegionsParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdCore1Regions parent runs
  twinFields <- writeStageTwin parent twinPath (U.word32At parent (fromIntegral Layout.imageBase + 16))
    (U.word32At owned (fromIntegral Layout.imageBase + 16)) twin
  writeColdStage bootPath sys owned [("cold-core1-regions-sd.json", withFields report twinFields)]

-- | The image the runtime-helper stage accepts: provisional KD2, owned.
runtimeHelperParents :: [String]
runtimeHelperParents = ["dfb9656e4ba54a22d935e79cfd877f754d2db983969f1d0a16b8d3e5bdf731d0"]

-- | A stock image, its bytes, its contract and its linked runs.
data HelperImage = HelperImage Helpers.Image B.ByteString Helpers.Contract [B.ByteString]

-- | Stock words that decode as branches into a replaced helper and never run: four data words, and a call at 0x89bf20 in
-- a routine only stock's ldivmod calls.
helperIdleWords :: Helpers.Image -> [(Word32, Word32)]
helperIdleWords image = case image of
  Helpers.Image4 -> [(0x4308cc, 0x9a11af10), (0x7ddc6c, 0x0afd108c), (0x7e7d30, 0xcb02d19c), (0x101f1cc, 0x0adc0adb), (0x89bf20, 0xeb00001b)]
  Helpers.LoaderA -> []
  Helpers.LoaderB -> []

-- | RT1: runtime helpers over their stock extents, and the record's build id. The twin carries the record change alone.
composeColdRuntimeHelpers :: Helpers.Selection -> B.ByteString -> [HelperImage] -> IO AppendStage
composeColdRuntimeHelpers selection parent images = do
  rows <- concat <$> forM images (\(HelperImage image stock contract linked) -> do
    H.ensure (sha stock == Helpers.contractStock contract && sha stock == helperImageDigest image)
      ("the runtime-helper stage requires the stock bytes of " ++ Helpers.imageName image)
    checked (Helpers.replaceRuns selection image contract stock parent linked))
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      bss = R.Bss (U.word32At header 20) (U.word32At header 24)
      priorId = U.word32At header 16
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
      body = atOffset parent first (fromIntegral (priorEnd - first))
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) bss body)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior) && build /= priorId) "parent record differs from its CRC or bounds"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) bss body)
  let recordChange = (Layout.imageBase, prior, record)
  owned <- composeChanges parent (recordChange : rows)
  forM_ images $ \(HelperImage image _ contract _) -> do
    let crossing = [(Helpers.branchAt found, Helpers.branchTarget found) | found <- Helpers.interiorBranches selection image contract owned
                     , (Helpers.branchAt found, Helpers.branchWord found) `notElem` helperIdleWords image]
    H.ensure (null crossing) ("a branch enters a helper past its entry: " ++ unwords [showHex at "" ++ "->" ++ showHex target "" | (at, target) <- take 16 crossing])
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = (Layout.imageBase, Layout.imageBase + Layout.headerBytes) : [(pc, pc + fromIntegral (B.length new)) | (pc,_,new) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "charger_callers" .= ownedCalls
    , "changed_spans" .= map span' changed ]))

helperImageDigest :: Helpers.Image -> String
helperImageDigest image = case image of
  Helpers.Image4 -> "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"
  Helpers.LoaderA -> "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882"
  Helpers.LoaderB -> "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec"

-- | The files of one stock image: itself, its contract and the prefix of its linked `PREFIX-<run>.bin`.
data HelperFiles = HelperFiles {stockFile :: FilePath, contractFile :: FilePath, runPrefix :: FilePath}

stageColdRuntimeHelpers :: Helpers.Selection -> FilePath -> FilePath -> [(Helpers.Image, HelperFiles)] -> Maybe FilePath -> IO ()
stageColdRuntimeHelpers selection bootPath sysPath sources twinPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  images <- forM sources $ \(image, files) ->
    HelperImage image <$> H.readRegular 0x300000 (stockFile files)
      <*> (H.readRegular 0x10000 (contractFile files) >>= checked . Helpers.parseContract image)
      <*> mapM (\(Helpers.Run name extent) -> H.readRegular (Helpers.extentBytes extent) (runPrefix files ++ "-" ++ name ++ ".bin")) (Helpers.runs image)
  H.ensure (sha parent `elem` runtimeHelperParents && sha sys == coldSysDigest) "the stage requires an admitted parent FFBOOT and FFSYS"
  checked (Guards.guardsPublished parent)
  AppendStage owned twin report <- composeColdRuntimeHelpers selection parent images
  twinFields <- writeStageTwin parent twinPath (U.word32At parent (fromIntegral Layout.imageBase + 16))
    (U.word32At owned (fromIntegral Layout.imageBase + 16)) twin
  writeColdStage bootPath sys owned [("cold-runtime-helpers-sd.json", withFields report (("stock_helpers" .= map kept images) : twinFields))]
  where
    kept (HelperImage image _ contract _) = object ["image" .= Helpers.imageName image, "helpers" .= map Helpers.helperSymbol (Helpers.keptStock selection contract)]

-- | Replaces the owned runtime helpers with another link of the same extents, for an image that took them by RT1. Each
-- source is an image with the prefixes of its old and its new linked runs.
stageColdHelpersUpdate :: [(Helpers.Image, FilePath, FilePath)] -> FilePath -> FilePath -> FilePath -> IO ()
stageColdHelpersUpdate sources bootPath sysPath twinPath = do
  pieces <- concat <$> forM sources (\(image, oldPrefix, newPrefix) -> forM (Helpers.runs image) $ \(Helpers.Run name extent) -> do
    let linked prefix = H.readRegular (Helpers.extentBytes extent) (prefix ++ "-" ++ name ++ ".bin")
    old <- linked oldPrefix
    new <- linked newPrefix
    H.ensure (all ((== Helpers.extentBytes extent) . B.length) [old, new]) ("a linked run " ++ name ++ " has another length")
    pure (Helpers.imageName image ++ "-" ++ name, Helpers.extentStart extent, old, new))
  let changes = [ Guards.Change (start + at) before after | (_, start, old, new) <- pieces, at <- [0, 4 .. fromIntegral (B.length old) - 4]
                , let before = U.word32At old (fromIntegral at); after = U.word32At new (fromIntegral at), before /= after ]
  stageInPlace "cold-runtime-helpers-update-sd.json"
    ["runs" .= [object ["run" .= name, "old_sha256" .= sha old, "new_sha256" .= sha new] | (name, _, old, new) <- pieces, old /= new]]
    (\parent -> case [at | Guards.Change at before _ <- changes, Guards.wordAt parent at /= before] of
      [] -> Right changes
      at : _ -> Left ("the parent does not hold the old helpers at 0x" ++ showHex at "")) bootPath sysPath twinPath

-- | Closes stock's operation log in an owned FFBOOT and its full stock twin. `composeColdWitness` copies the record's
-- build id into the witness block, so this stage precedes it.
stageColdLogClosed :: FilePath -> FilePath -> FilePath -> IO ()
stageColdLogClosed bootPath sysPath twinPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  twinParent <- H.readRegular 0x2000000 twinPath
  H.ensure (sha sys == coldSysDigest && B.length parent == B.length twinParent) "the stage requires the admitted FFSYS and a twin of the parent's length"
  let imageId image = U.word32At image (fromIntegral Layout.imageBase + 16)
      close image = do
        row@(pc, old, new) <- checked (OperationLog.closeOperationLog image)
        let build = R.crc32 (B.concat (map U.putWord32 [imageId image, pc, new]))
        H.ensure (build /= imageId image) "the patch does not change the build id"
        retagged <- retagTwin (imageId image) build image
        closed <- composeChanges retagged [(pc, U.putWord32 old, U.putWord32 new)]
        _ <- checked (Charger.prove closed)
        pure (row, closed)
      span' owned (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  ((pc, old, new), owned) <- close parent
  (_, twin) <- close twinParent
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-log-closed-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "twin_parent_ffboot_sha256" .= sha twinParent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= imageId owned, "parent_build_id" .= imageId parent
    , "stock_role_build_id" .= imageId twin, "stock_role_parent_build_id" .= imageId twinParent
    , "patches" .= [object ["pc" .= pc, "stock" .= old, "owned" .= new]]
    , "changed_spans" .= map (span' owned) [(Layout.imageBase, Layout.imageBase + Layout.headerBytes), (pc, pc + 4)] ])]

-- | An image with @changes@ made and a record of the new body, its build id drawn from the old one and the changes. The body
-- grows to the last changed word of the fixed bank.
applyGuardChanges :: B.ByteString -> [Guards.Change] -> IO B.ByteString
applyGuardChanges image [] = pure image
applyGuardChanges image changes = do
  let prior = U.word32At image (fromIntegral Layout.imageBase + 16)
      build = R.crc32 (B.concat (map U.putWord32 (prior : concat [[Guards.changeAddress c, Guards.changeNew c] | c <- changes])))
      header = atOffset image Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      end = maximum (priorEnd : [Guards.changeAddress c + 4 | c <- changes, Guards.changeAddress c >= first, Guards.changeAddress c < Layout.imageLimit])
      bssOf bodyEnd = case (U.word32At header 20, U.word32At header 24) of
        (low, high) | low == high -> R.Bss (max low bodyEnd) (max low bodyEnd)
        (low, high) -> R.Bss low high
      record build' bodyEnd boot = R.makeRecord (R.BuildId build') (R.BodyBounds first bodyEnd) (bssOf bodyEnd) (atOffset boot first (fromIntegral (bodyEnd - first)))
  held <- checked (record prior priorEnd image)
  H.ensure (held == atOffset image Layout.imageBase (B.length held)) "the parent's record differs from its CRC, bounds or build id"
  H.ensure (build /= prior) "the changes do not change the build id"
  changed <- composeChanges image [(Guards.changeAddress c, U.putWord32 (Guards.changeOld c), U.putWord32 (Guards.changeNew c)) | c <- changes]
  new <- checked (record build end changed)
  let headerBytes = fromIntegral Layout.headerBytes
  final <- composeChanges changed [(Layout.imageBase, header, B.take headerBytes new)]
  _ <- checked (Charger.prove final)
  pure final

guardChangeRows :: [Guards.Change] -> [Value]
guardChangeRows changes = [object ["address" .= Guards.changeAddress c, "old" .= Guards.changeOld c, "new" .= Guards.changeNew c] | c <- changes]

-- | Whether a stage's full stock twin takes the changes of the owned image.
data TwinChanges = TwinTakesChanges | TwinKeepsParent deriving (Eq)

-- | Publishes the word changes, and the spans they claim in retired fill, that @changesOf@ reads from an owned FFBOOT.
stageColdChanges :: FilePath -> TwinChanges -> [Pair] -> (B.ByteString -> Either String ([(Word32, Word32)], [Guards.Change]))
  -> FilePath -> FilePath -> FilePath -> IO ()
stageColdChanges = stageColdChangesListed id

-- | 'stageColdChanges' whose receipt lists only the changes @listed@ keeps. Its changed spans still hold them all.
stageColdChangesListed :: ([Guards.Change] -> [Guards.Change]) -> FilePath -> TwinChanges -> [Pair] -> (B.ByteString -> Either String ([(Word32, Word32)], [Guards.Change]))
  -> FilePath -> FilePath -> FilePath -> IO ()
stageColdChangesListed listed reportName twinTakes fields changesOf bootPath sysPath twinPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  twinParent <- H.readRegular 0x2000000 twinPath
  H.ensure (sha sys == coldSysDigest && B.length parent == B.length twinParent) "the stage requires the admitted FFSYS and a twin of the parent's length"
  (occupied, changes) <- checked (changesOf parent)
  H.ensure (not (null changes)) "the stage changes nothing"
  owned <- applyGuardChanges parent changes
  twin <- if twinTakes == TwinKeepsParent then pure twinParent else do
    twinChanges <- checked (changesOf twinParent)
    H.ensure ((occupied, changes) == twinChanges) "the owned image and its twin take different changes"
    applyGuardChanges twinParent changes
  let imageId image = U.word32At image (fromIntegral Layout.imageBase + 16)
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [(reportName, object (
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "twin_parent_ffboot_sha256" .= sha twinParent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= imageId owned, "parent_build_id" .= imageId parent
    , "stock_role_build_id" .= imageId twin, "stock_role_parent_build_id" .= imageId twinParent
    , "patches" .= guardChangeRows (listed changes)
    , "occupied" .= [object ["start" .= low, "end" .= high] | (low, high) <- occupied]
    , "changed_spans" .= map span' ((Layout.imageBase, Layout.imageBase + Layout.headerBytes)
        : mergeWords (sort (map Guards.changeAddress changes))) ] ++ fields))]
  where
    mergeWords (a : rest) = go a (a + 4) rest
    mergeWords [] = []
    go low high (a : rest) | a == high = go low (a + 4) rest
                           | otherwise = (low, high) : go a (a + 4) rest
    go low high [] = [(low, high)]

-- | `Guards.guardChanges`, in the owned image and its twin. The stage follows `cold-log-closed` and, like it, precedes
-- `cold-witness`.
stageColdNandGuards :: Guards.RowSet -> FilePath -> FilePath -> FilePath -> IO ()
stageColdNandGuards rows = stageColdChanges "cold-nand-guards-sd.json" TwinTakesChanges
  [ "rows" .= show rows
  , "pages" .= [object ["start" .= Table.pageStart p, "bytes" .= Table.pageBytes p] | rows /= Guards.NoRows, p <- Table.currentGroups,
      Table.pageName p `elem` ["guard", "guard_requests", "start_status"]] ]
  (fmap ((,) []) . Guards.guardChanges rows)

-- | `Loops.heldLoopChanges`, over an owned image that carries the witness's fault path.
stageColdHeldLoops :: FilePath -> FilePath -> FilePath -> IO ()
stageColdHeldLoops = stageColdChanges "cold-held-loops-sd.json" TwinKeepsParent ["held_loop_table" .= ("0x" ++ showHex HeldLoops.heldLoopTable "")] $ \parent -> do
  stockFault <- branch Call witnessFault 0x41668
  if U.word32At parent (fromIntegral witnessFault) /= stockFault && U.word32At parent (fromIntegral witnessFaultB) == 0xeafffffe
    then Loops.heldLoopChanges parent
    else Left "the parent does not carry the witness's fault path"

-- | Replaces the linked file service with another link of the same entries. The card layout words the journal stage bound
-- stay. A service with the journal's copy in the card area has its spins as owned panics: the new link gets them too, the
-- changed ELF goes beside the image, and the twin stays the parent's. Otherwise the twin takes the same changes.
stageColdServiceUpdate :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdServiceUpdate oldPath newPath bootPath sysPath twinPath = do
  oldElf <- H.readRegular 0x800000 oldPath
  newElf <- H.readRegular 0x800000 newPath
  old <- checked (FS.bindColdFileService oldElf)
  new <- checked (FS.bindColdFileService newElf)
  case FS.journalPlace old of
    Just (FS.InFileAndArea _) -> do
      let changesOf parent = JournalPlace.updateService (fst InPlace.routingBody + 4) (mediaHooked parent) old new parent
      bound <- H.readRegular 0x2000000 bootPath >>= checked . (\parent -> InPlace.applyChanges parent <$> changesOf parent)
      patched <- checked (boundElf newElf new bound)
      stageInPlace reportName ["elf_sha256" .= sha patched, "linked_elf_sha256" .= sha newElf, "parent_elf_sha256" .= sha oldElf] changesOf bootPath sysPath twinPath
      work <- getEnv "XM1_RUN_WORK"
      B.writeFile (work </> "cold-file-service.elf") patched
    _ -> stageColdChanges reportName TwinTakesChanges ["elf_sha256" .= sha newElf, "parent_elf_sha256" .= sha oldElf]
      (fmap ((,) []) . serviceChanges oldElf newElf) bootPath sysPath twinPath
  where reportName = "cold-service-update-sd.json"

serviceChanges :: B.ByteString -> B.ByteString -> B.ByteString -> Either String [Guards.Change]
serviceChanges oldElf newElf parent = do
  old <- FS.bindColdFileService oldElf >>= FS.selectFileServiceCut FS.WholeFileServiceJournal
  new <- FS.bindColdFileService newElf >>= FS.selectFileServiceCut FS.WholeFileServiceJournal
  let entries service = [(pc, bytes) | FS.Span pc bytes <- FS.coldRetired service]
      layout = maybe [] (\at -> [at + 4, at + 8, at + 12]) (FS.journalPlanAddress =<< FS.coldJournalProbe new)
      (was, is) = (JournalPlace.serviceWords old, JournalPlace.serviceWords new)
      held at = U.word32At parent (fromIntegral at)
  unless (FS.journalPlace old == FS.journalPlace new) (Left "the two file service links keep their journals in different places")
  unless (not (JournalPlace.losesStops old new)) (Left "the parent's file service has its spins as panics")
  unless (JournalPlace.holdsService parent old && all ((== 0) . held) (M.keys (is `M.difference` was)))
    (Left "the parent bank does not hold the old file service link below zero bytes")
  unless (FS.spanAddress (FS.coldBody old) == FS.spanAddress (FS.coldBody new) && entries old == entries new)
    (Left "the two file service links differ outside their bodies")
  pure [Guards.Change at (held at) word | (at, word) <- M.toAscList (is <> (0 <$ was)), at `notElem` layout, held at /= word]

-- | Adds the startup journal's copy in the card area ('JournalPlace.copyJournal'). The changed ELF goes beside the image.
-- Each of @groups@ leaves the journal's row table with a "-" before its name, or joins it with a "+".
stageColdJournalArea :: [String] -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdJournalArea groups oldPath newPath bootPath sysPath twinPath = do
  oldElf <- H.readRegular 0x800000 oldPath
  newElf <- H.readRegular 0x800000 newPath
  old <- checked (FS.bindColdFileService oldElf)
  new <- checked (FS.bindColdFileService newElf)
  declared <- checked (FS.bindJournalRows newElf)
  let changesOf parent = (<>) <$> serviceOf parent <*> tableOf parent
      tableOf = if null groups then const (Right []) else regrouped declared [name | '-' : name <- groups] [name | '+' : name <- groups]
      serviceOf parent = JournalPlace.copyJournal (fst InPlace.routingBody + 4) (mediaHooked parent) old new parent
  bound <- H.readRegular 0x2000000 bootPath >>= checked . (\parent -> InPlace.applyChanges parent <$> changesOf parent)
  patched <- checked (boundElf newElf new bound)
  H.ensure (all ((`elem` ["-", "+"]) . take 1) groups) "a group is not named with - or +"
  stageInPlace "cold-journal-area-sd.json" ["row_groups" .= groups, "elf_sha256" .= sha patched, "linked_elf_sha256" .= sha newElf, "parent_elf_sha256" .= sha oldElf] changesOf bootPath sysPath twinPath
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "cold-file-service.elf") patched

-- | The changes to the journal's row table when @dropped@ leave it and @added@ join it.
regrouped :: FS.JournalRows -> [String] -> [String] -> B.ByteString -> Either String [Guards.Change]
regrouped declared dropped added parent = do
  let layout = Table.RowLayout (FS.rowsTable declared) (FS.rowsFirstRow declared) (FS.rowsTableEnd declared)
        (FS.rowsSlotStart declared) (FS.rowsSlotEnd declared) (FS.rowsWindows declared)
      word at = U.word32At parent (fromIntegral at)
  wanted <- Table.regroup layout dropped added word
  pure [Guards.Change at (word at) new | (at, new) <- wanted, word at /= new]

-- | Whether the media task's entry goes through the start-up check.
mediaHooked :: B.ByteString -> Word32 -> Bool
mediaHooked parent pc = pc == Check.runAddress Check.MediaHook
  && Guards.jump pc (Check.runAddress Check.Check) == Right (U.word32At parent (fromIntegral pc))

-- | KD4c: 'Vectors.vectorChanges', the file service whose journal writer takes the switch's steps, and the steps' row in the
-- place of K6's and the start-up check's. The changed ELF goes beside the image.
stageColdVectors :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdVectors pathA pathB waitPath oldPath newPath bootPath sysPath = do
  files <- mapM (H.readRegular 0x4000000) [pathA, pathB, waitPath]
  linked <- mapM (checked . DomainB.linked) files
  links <- case linked of
    [a, b, wait] -> pure (Vectors.Links a b wait)
    _ -> fail "three links"
  oldElf <- H.readRegular 0x800000 oldPath
  newElf <- H.readRegular 0x800000 newPath
  old <- checked (FS.bindColdFileService oldElf)
  new <- checked (FS.bindColdFileService newElf)
  declared <- checked (FS.bindJournalRows newElf)
  let changesOf parent = concat <$> sequence
        [ Vectors.vectorChanges links parent
        , JournalPlace.updateService (fst InPlace.routingBody + 4) (mediaHooked parent) old new parent
        , regrouped declared ["own_first", "helper_check"] ["vectors"] parent ]
  bound <- H.readRegular 0x2000000 bootPath >>= checked . (\parent -> InPlace.applyChanges parent <$> changesOf parent)
  patched <- checked (boundElf newElf new bound)
  stageInPlace "cold-vectors-sd.json"
    [ "links" .= [object ["unit" .= name, "elf_sha256" .= sha bytes] | (name, bytes) <- zip ["vectors-a", "vectors-b", "vector-wait" :: String] files]
    , "elf_sha256" .= sha patched, "linked_elf_sha256" .= sha newElf, "parent_elf_sha256" .= sha oldElf ] changesOf bootPath sysPath bootPath
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "cold-file-service.elf") patched

-- | The linked ELF with the words the image holds.
boundElf :: B.ByteString -> FS.ColdFileService -> B.ByteString -> Either String B.ByteString
boundElf input service image = do
  elf <- E.parseElf input
  let place at = [fromIntegral (E.sectionOffset s + at - E.sectionAddress s) | s <- E.elfSections elf, E.sectionAllocated s, E.sectionType s == 1
        , at >= E.sectionAddress s, at < E.sectionAddress s + E.sectionSize s]
      changed = [(offset, word) | (at, linked) <- M.toList (JournalPlace.serviceWords service), let word = U.word32At image (fromIntegral at)
        , word /= linked, at `notElem` layout, offset <- place at]
      layout = maybe [] (\at -> [at + 4, at + 8, at + 12]) (FS.journalPlanAddress =<< FS.coldJournalProbe service)
  pure (foldl (\bytes (offset, word) -> B.take offset bytes <> U.putWord32 word <> B.drop (offset + 4) bytes) input changed)

-- | An APP1a stage: `stageInPlace` with the settings extents still stock.
stageApp1 :: FilePath -> [Pair] -> B.ByteString -> (B.ByteString -> Either String [Guards.Change]) -> FilePath -> FilePath -> FilePath -> IO ()
stageApp1 reportName fields image4 changesOf = stageInPlace reportName fields $ \parent -> do
  changes <- changesOf parent
  InPlace.keepsStock [(low, atOffset image4 (low - 0x61c400) (fromIntegral (high - low))) | (low, high) <- InPlace.settingsExtents] (InPlace.applyChanges parent changes)
  pure changes

-- | @changesOf@ over a parent that carries KD2's guards, which the result still holds. Past stock's own code, the result names
-- the state of no unit placed in it from outside. The twin stays the parent's.
stageInPlace :: FilePath -> [Pair] -> (B.ByteString -> Either String [Guards.Change]) -> FilePath -> FilePath -> FilePath -> IO ()
stageInPlace = stageInPlaceListed id

stageInPlaceListed :: ([Guards.Change] -> [Guards.Change]) -> FilePath -> [Pair] -> (B.ByteString -> Either String [Guards.Change]) -> FilePath -> FilePath -> FilePath -> IO ()
stageInPlaceListed listed reportName fields changesOf bootPath sysPath twinPath = do
  refuseControlParent bootPath
  receipts <- map fst <$> parentLineage (takeDirectory bootPath)
  links <- map snd <$> knownLinks bootPath
  twin <- H.readRegular 0x2000000 twinPath
  let placed = [(name, unit) | ColdUnit name unit _ _ <- coldUnits, name == reportName || any (("-" ++ name) `isSuffixOf`) receipts]
      stockNames = InPlace.stateNames placed [] twin
  stageColdChangesListed listed reportName TwinKeepsParent fields (\parent -> do
    changes <- changesOf parent
    let image = InPlace.applyChanges parent changes
    Guards.guardsHeld image
    case InPlace.stateNames placed links image \\ stockNames of
      [] -> pure ()
      names -> Left ("the image names units' state from outside: " ++ unwords [name ++ ":0x" ++ showHex at (">0x" ++ showHex to "") | (name, (at, to)) <- take 20 names])
    when (faceSearchReport `elem` map fst placed) $ case TaskStack.refusals TaskStack.faceSearchStack image of
      [] -> pure ()
      problems -> Left ("the image and the face search: " ++ intercalate "; " problems)
    pure ([], changes)) bootPath sysPath twinPath

faceSearchReport :: FilePath
faceSearchReport = "cold-face-search-sd.json"

-- | A stage's report, its unit, the unit's stock image as the parent and the twin hold it, and the reports of the stages
-- the parent must come from, or `DomainBOwned`: KD3b in the parent itself.
data ColdUnit = ColdUnit FilePath InPlace.Unit (E.Elf -> B.ByteString -> Either String InPlace.Stock) [Need]

data Need = Report FilePath | DomainBOwned

coldUnits :: [ColdUnit]
coldUnits =
  [ coldTimeServices
  , coldTaskCreation
  , coldKernelWrappers
  , coldStartUp
  , coldFlickerDetector
  , coldCaptureFloor
  , coldExposureEvaluation
  , coldExposureLight
  , coldWhiteBalance
  , coldExposureCorrection
  , coldShotBalance
  , coldShotTargets
  , coldFrameMeasurement
  , coldFrameEvaluation
  , coldFrameBalance
  , coldLoaderServicesA
  , coldLoaderServicesB
  , coldLoaderStart
  , coldPeerStart
  , coldSerialPort
  , coldInput
  , coldClocks
  , coldAdc
  , coldClockChip
  , coldLamps
  , coldTelevision
  , coldCalendar
  , coldKeySounds
  , coldSilentSound
  , coldFaceSearch
  , coldPanelTask
  , coldOutputTask
  , coldLoadedAreas
  , coldImageInput
  , coldImageStatistics
  , coldImageLevels
  , coldImageOutputs
  , coldImageParameters
  , coldImagePage11
  , coldImageSensorClocks
  , coldImageSensorSupply
  , coldWindowConverter
  , coldDevelopmentDrivers
  , coldTimerChannels ]

coldTimeServices, coldTaskCreation, coldKernelWrappers, coldStartUp, coldFlickerDetector, coldCaptureFloor, coldExposureEvaluation, coldExposureLight, coldWhiteBalance, coldExposureCorrection, coldShotBalance, coldShotTargets, coldFrameMeasurement, coldFrameEvaluation, coldFrameBalance, coldLoaderServicesA, coldLoaderServicesB, coldLoaderStart, coldPeerStart, coldSerialPort, coldInput, coldClocks, coldAdc, coldClockChip, coldLamps, coldTelevision, coldCalendar, coldKeySounds, coldSilentSound, coldFaceSearch, coldPanelTask, coldOutputTask, coldLoadedAreas, coldImageInput, coldImageStatistics, coldImageLevels, coldImageOutputs, coldImageParameters, coldImagePage11, coldImageSensorClocks, coldImageSensorSupply, coldWindowConverter, coldDevelopmentDrivers, coldTimerChannels :: ColdUnit
coldTimeServices = ColdUnit "cold-time-services-sd.json" InPlace.timeServices (const sameStock) []
coldTaskCreation = ColdUnit "cold-task-creation-sd.json" InPlace.taskCreation (const sameStock) []
coldKernelWrappers = ColdUnit "cold-kernel-wrappers-sd.json" InPlace.kernelWrappers (const sameStock) [Report "cold-time-services-sd.json", Report "cold-task-creation-sd.json"]
coldStartUp = ColdUnit "cold-start-up-sd.json" InPlace.startUp InPlace.startStock [Report "cold-kernel-wrappers-sd.json"]
coldSerialPort = ColdUnit "cold-serial-port-sd.json" InPlace.serialPort (const sameStock) []
coldInput = ColdUnit "cold-input-sd.json" InPlace.input (const sameStock) []
coldClocks = ColdUnit "cold-clocks-sd.json" InPlace.clocks (const sameStock) []
coldAdc = ColdUnit "cold-adc-sd.json" InPlace.adc (const sameStock) []
coldClockChip = ColdUnit "cold-clock-chip-sd.json" InPlace.clockChip (const sameStock) []
coldLamps = ColdUnit "cold-lamps-sd.json" InPlace.lamps (const sameStock) []
coldTelevision = ColdUnit "cold-television-sd.json" InPlace.television (const sameStock) []
coldCalendar = ColdUnit "cold-calendar-sd.json" InPlace.calendar (const sameStock) []
coldKeySounds = ColdUnit "cold-key-sounds-sd.json" InPlace.keySounds (const sameStock) []
-- Without the key sounds' unit a request would go to a sound task that no longer starts.
coldSilentSound = ColdUnit "cold-silent-sound-sd.json" InPlace.silentSound (const sameStock) [Report "cold-key-sounds-sd.json"]
coldFaceSearch = ColdUnit faceSearchReport InPlace.faceSearch (const sameStock) []
coldOutputTask = ColdUnit "cold-output-task-sd.json" InPlace.outputTask (const sameStock) []
coldPanelTask = ColdUnit "cold-panel-task-sd.json" InPlace.panelTask (const sameStock) []
coldLoadedAreas = ColdUnit "cold-loaded-areas-sd.json" InPlace.loadedAreas (const sameStock) []
coldFlickerDetector = ColdUnit "cold-flicker-detector-sd.json" InPlace.flickerDetector (const sameStock) []
coldCaptureFloor = ColdUnit "cold-capture-floor-sd.json" InPlace.captureFloor (const sameStock) []
coldExposureEvaluation = ColdUnit "cold-exposure-evaluation-sd.json" InPlace.exposureEvaluation (const sameStock) []
coldExposureLight = ColdUnit "cold-exposure-light-sd.json" InPlace.exposureLight (const sameStock) []
coldWhiteBalance = ColdUnit "cold-white-balance-sd.json" InPlace.whiteBalance (const sameStock) []
coldExposureCorrection = ColdUnit "cold-exposure-correction-sd.json" InPlace.exposureCorrection (const sameStock) []
coldShotBalance = ColdUnit "cold-shot-balance-sd.json" InPlace.shotBalance (const sameStock) []
coldShotTargets = ColdUnit "cold-shot-targets-sd.json" InPlace.shotTargets (const sameStock) []
-- Core 1 runs all three.
coldFrameMeasurement = ColdUnit "cold-frame-measurement-sd.json" InPlace.frameMeasurement (const sameStock) [DomainBOwned]
coldFrameEvaluation = ColdUnit "cold-frame-evaluation-sd.json" InPlace.frameEvaluation (const sameStock) [DomainBOwned]
coldFrameBalance = ColdUnit "cold-frame-balance-sd.json" InPlace.frameBalance (const sameStock) [DomainBOwned]
coldLoaderServicesA = ColdUnit "cold-loader-services-a-sd.json" InPlace.loaderServicesA (const sameStock) []
coldLoaderServicesB = ColdUnit "cold-loader-services-b-sd.json" InPlace.loaderServicesB (const sameStock) []
coldLoaderStart = ColdUnit "cold-loader-start-sd.json" InPlace.loaderStart (const (hookedLoader 0x40000)) [Report "cold-vectors-sd.json"]
coldPeerStart = ColdUnit "cold-peer-start-sd.json" InPlace.peerStart (const (hookedLoader 0xd0000)) [Report "cold-loader-start-sd.json"]
coldImageInput = ColdUnit "cold-image-input-sd.json" InPlace.imageInput (const sameStock) []
coldImageStatistics = ColdUnit "cold-image-statistics-sd.json" InPlace.imageStatistics (const sameStock) []
coldImageLevels = ColdUnit "cold-image-levels-sd.json" InPlace.imageLevels (const sameStock) []
coldImageOutputs = ColdUnit "cold-image-outputs-sd.json" InPlace.imageOutputs (const sameStock) []
coldImageParameters = ColdUnit "cold-image-parameters-sd.json" InPlace.imageParameters (const sameStock) []
coldImagePage11 = ColdUnit "cold-image-page-11-sd.json" InPlace.imagePage11 (const sameStock) []
coldImageSensorClocks = ColdUnit "cold-image-sensor-clocks-sd.json" InPlace.imageSensorClocks (const sameStock) []
coldImageSensorSupply = ColdUnit "cold-image-sensor-supply-sd.json" InPlace.imageSensorSupply (const sameStock) []
coldWindowConverter = ColdUnit "cold-window-converter-sd.json" InPlace.windowConverter (const sameStock) []
coldDevelopmentDrivers = ColdUnit "cold-development-drivers-sd.json" InPlace.developmentDrivers (const sameStock) []
coldTimerChannels = ColdUnit "cold-timer-channels-sd.json" InPlace.timerChannels (const sameStock) []

-- | A loader with the witness's hooks.
hookedLoader :: Word32 -> B.ByteString -> Either String InPlace.Stock
hookedLoader base loader = sameStock (B.concat (go base loader [hook | hook@(at, _) <- InPlace.loaderHooks, at >= base, at < base + 0x10000]))
  where
    go _ rest [] = [rest]
    go at rest ((hook, word) : more) = let (before, after) = B.splitAt (fromIntegral (hook - at)) rest in before : U.putWord32 word : go (hook + 4) (B.drop 4 after) more

sameStock :: B.ByteString -> Either String InPlace.Stock
sameStock stock = Right (InPlace.Stock stock stock)

-- | Places a unit over its stock code. The parent or an image it was staged from must hold the Root image of
-- @rootPrefix@, whose link must be `lens_absent_only`; the result is.
stageColdUnit :: ColdUnit -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUnit unit = stageColdUnitWith unit [] (const (Right []))

-- | `stageColdUnit` with further report fields and changes. The changes to the words of `InPlace.loaderHooks` do not apply.
stageColdUnitWith :: ColdUnit -> [Pair] -> (B.ByteString -> Either String [Guards.Change]) -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUnitWith cold@(ColdUnit _ unit _ _) fields further stockPath elfPath rootPrefix bootPath sysPath twinPath = do
  stockImage <- case InPlace.unitImage unit of
    InPlace.LoaderA -> canonicalLoader "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882" stockPath
    InPlace.LoaderB -> canonicalLoader "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec" stockPath
    InPlace.Image4 -> canonicalImage4 stockPath
    InPlace.Image5 -> canonicalImage5 stockPath
  stageColdUnitOver cold fields further stockImage elfPath rootPrefix bootPath sysPath twinPath

-- | `stageColdUnit` for a unit that has code in image 5 too.
stageColdUnitInBoth :: ColdUnit -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUnitInBoth unit image4Path image5Path elfPath rootPrefix bootPath sysPath twinPath = do
  image4 <- canonicalImage4 image4Path
  image5 <- canonicalImage5 image5Path
  stageColdUnitOver unit [] (const (Right [])) (InPlace.withImage5 image4 image5) elfPath rootPrefix bootPath sysPath twinPath

stageColdUnitOver :: ColdUnit -> [Pair] -> (B.ByteString -> Either String [Guards.Change]) -> B.ByteString -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUnitOver (ColdUnit reportName unit stockOf needs) fields further stockImage elfPath rootPrefix bootPath sysPath twinPath = do
  input <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf input)
  stock <- checked (stockOf elf stockImage)
  placed <- checked (InPlace.unitPlaced unit (InPlace.parentStock stock) elf)
  deep <- checked (InPlace.overLimit unit elf)
  H.ensure (null deep) ("the unit takes too much stack below: " ++ unwords ["0x" ++ showHex at (" (" ++ show bytes ++ " B)") | (at, bytes) <- deep])
  parent <- H.readRegular 0x2000000 bootPath
  twin <- H.readRegular 0x2000000 twinPath
  receipts <- parentLineage (takeDirectory bootPath)
  links <- map snd <$> knownLinks bootPath
  forM_ (InPlace.excluded unit parent) $ \(at, does) -> H.failH ("the parent's branch at 0x" ++ showHex at (" " ++ does))
  forM_ needs $ \need -> case need of
    Report report -> H.ensure (any ((("-" ++ report) `isSuffixOf`) . fst) receipts) ("the parent has no " ++ report ++ " in its lineage")
    DomainBOwned -> checked (DomainB.domainBOwned parent)
  root <- rootBody rootPrefix
  link <- H.readRegular 0x1000000 (rootPrefix ++ ".bin")
  H.ensure (InPlace.stagedFrom [ (owned, from, body == Just (sha root) || updated == Just (sha link))
                               | (_, bytes) <- receipts, Right (Receipt owned from body updated) <- [eitherDecodeStrict' bytes] ] (sha parent))
    "neither the parent nor an image it was staged from is lens_absent_only: no receipt names the given Root image"
  either (\reason -> H.failH ("the twin: " ++ reason)) pure (InPlace.unitHeldStock unit (InPlace.twinStock stock) twin)
  either (\reason -> H.failH ("the parent: " ++ reason)) pure (InPlace.unitHeldStock unit (InPlace.parentStock stock) parent)
  let inLoader = InPlace.unitImage unit `elem` [InPlace.LoaderA, InPlace.LoaderB]
      strays = InPlace.strayBranches unit links parent
      sites = unwords . map (\(at, to) -> "0x" ++ showHex at (">0x" ++ showHex to "")) . take 20
      -- A loader's addresses are small numbers, which data holds too.
      pointers = if inLoader then [] else InPlace.strayPointers unit links parent
  H.ensure (null strays) ("the parent branches past the unit's entries: " ++ sites strays)
  H.ensure (null pointers) ("the parent points past the unit's entries: " ++ sites pointers)
  stageInPlace reportName (["elf_sha256" .= sha input, "root_body_sha256" .= sha root, "lens_absent_only" .= True] ++ placedFields placed ++ fields)
    (\image -> (<>) . filter ((`notElem` map fst InPlace.loaderHooks) . Guards.changeAddress) <$> InPlace.placeOver placed image <*> further image) bootPath sysPath twinPath

-- | KD5a: loader A's start, the failure routine with its codes 6 to 8, the lock wait that counts before the tick start too,
-- the test terminal as a push on SYS mode's stack,
-- the vector entries without core 0's switch, and the file service whose journal reads the interrupt stack to its new end.
-- The changed service ELF goes beside the image.
stageColdLoaderStart :: FilePath -> FilePath -> (FilePath, FilePath) -> (FilePath, FilePath) -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdLoaderStart loader failurePath (oldVectors, newVectors) (oldService, newService) elfPath rootPrefix bootPath sysPath twinPath = do
  routine <- H.readRegular 0x1000 failurePath
  vectorFiles <- mapM (H.readRegular 0x4000000) [oldVectors, newVectors]
  vectors <- mapM (checked . DomainB.linked) vectorFiles
  serviceFiles <- mapM (H.readRegular 0x800000) [oldService, newService]
  services <- mapM (checked . FS.bindColdFileService) serviceFiles
  let further parent = case (vectors, services) of
        ([was, is], [old, new]) -> concat <$> sequence
          [ failureChanges routine parent, lockWaitChanges parent, Lamp.guardTerminal parent, Vectors.startedChanges was is parent, JournalPlace.updateService (fst InPlace.routingBody + 4) (mediaHooked parent) old new parent ]
        _ -> Left "two links of each"
  bound <- H.readRegular 0x2000000 bootPath >>= checked . (\parent -> InPlace.applyChanges parent <$> further parent)
  patched <- checked (boundElf (last serviceFiles) (last services) bound)
  stageColdUnitWith coldLoaderStart
    [ "failure_routine_sha256" .= sha routine, "vector_links_sha256" .= map sha vectorFiles, "service_sha256" .= sha patched, "linked_services_sha256" .= map sha serviceFiles ]
    further loader elfPath rootPrefix bootPath sysPath twinPath
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "cold-file-service.elf") patched

-- | KD5b: loader B's start, both loaders' vector entries without the switch, and the test terminal as before KD5a.
stageColdPeerStart :: FilePath -> (FilePath, FilePath) -> (FilePath, FilePath) -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdPeerStart loader (oldA, oldB) (newA, newB) elfPath rootPrefix bootPath sysPath twinPath = do
  files <- mapM (H.readRegular 0x4000000) [oldA, oldB, newA, newB]
  links <- mapM (checked . DomainB.linked) files
  let further parent = case links of
        [wasA, wasB, isA, isB] -> (<>) <$> Vectors.peerStartedChanges (wasA, wasB) (isA, isB) parent <*> Lamp.plainTerminal parent
        _ -> Left "four links"
  stageColdUnitWith coldPeerStart ["vector_links_sha256" .= map sha files] further loader elfPath rootPrefix bootPath sysPath twinPath

-- | The six words of `spin_stubs.rs` that read the timer count, by the ones that keep its low 15 bits.
lockWaitChanges :: B.ByteString -> Either String [Guards.Change]
lockWaitChanges parent = do
  let changes = [ Guards.Change (at + 4 * index) old new
                | (at, words') <- [(0xb2802c, [(0xe3012000, 0xe3e02a6f), (0xe34f2ff9, 0xe5922001), (0xe5922000, 0xe7ee2052)])
                                  , (0xb28048, [(0xe301c000, 0xe3e0ca6f), (0xe34fcff9, 0xe59cc001), (0xe59cc000, 0xe7eec05c)])]
                , (index, (old, new)) <- zip [0 ..] words' ]
  unless (all (\(Guards.Change at old _) -> U.word32At parent (fromIntegral at) == old) changes) (Left "the image does not hold the lock wait's timer reads")
  pure changes

-- | The records' failure routine at `0x6000` for the reviewed one of PL1. Refused: another routine in the image.
failureChanges :: B.ByteString -> B.ByteString -> Either String [Guards.Change]
failureChanges routine parent = do
  let (start, room) = (0x6000, 0x1000)
      held = B.take room (B.drop start parent)
      padded = routine <> B.replicate (room - B.length routine) 0xff
      reviewed = B.dropWhileEnd (== 0xff) held
  unless (sha (reviewed <> B.replicate (negate (B.length reviewed) `mod` 4) 0xff) == "ef9e25f412c3a1204066a78536f7b28806b82e10b2f93cb9b04fd0e3180fddfb")
    (Left "the image does not hold the reviewed failure routine")
  pure [Guards.Change (fromIntegral (start + at)) old new | at <- [0, 4 .. room - 4], let old = U.word32At held at; new = U.word32At padded at, old /= new]

-- | Replaces a unit's link with another one of the same extents and entries.
stageColdUnitUpdate :: FilePath -> InPlace.Unit -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUnitUpdate reportName unit image4Path oldPath newPath bootPath sysPath twinPath = do
  image4 <- canonicalImage4 image4Path
  old <- H.readRegular 0x1000000 oldPath
  new <- H.readRegular 0x1000000 newPath
  placed <- checked (do { before <- E.parseElf old; after <- E.parseElf new; InPlace.unitRelinked unit image4 before after })
  stageInPlace reportName (["elf_sha256" .= sha new, "parent_elf_sha256" .= sha old] ++ placedFields placed)
    (\parent -> do
      either (const (Left "the parent does not hold the unit's old link")) Right
        (InPlace.keepsStock [(InPlace.placedStart p, InPlace.placedStock p) | p <- placed] parent)
      InPlace.placeOver placed parent) bootPath sysPath twinPath

-- | The Root image a link prefix names. Refused: a link whose markers do not make it `lens_absent_only`.
rootBody :: FilePath -> IO B.ByteString
rootBody prefix = do
  flat <- H.readRegular 0x1000000 (prefix ++ ".bin")
  symbols <- H.readRegular 0x1000000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  [start, end] <- forM ["__root_start", "__root_end"] $ \name -> F.symbolAddress <$> checked (F.lookupSymbol symbols name)
  let image = B.take (fromIntegral (end - start)) flat
  policy <- checked (Lens.lensPolicy start image [Lens.Marker (F.symbolName s) (F.symbolAddress s) (F.symbolSize s) | s <- symbols])
  H.ensure (policy == Lens.LensAbsentOnlyImage) "the Root image is not lens_absent_only"
  pure image

-- | A stage receipt's image, its parent, the Root body it placed and the Root link it changed the parent's to.
data Receipt = Receipt String String (Maybe String) (Maybe String)
instance FromJSON Receipt where
  parseJSON = withObject "receipt" $ \o -> Receipt <$> o .: "ffboot_sha256" <*> o .: "parent_ffboot_sha256" <*> o .:? "body_sha256" <*> o .:? "new_link_sha256"

-- | Refuses an image staged from a control: it carries `controlMarker`, or a control's report is beside it or in its
-- lineage.
refuseControlParent :: FilePath -> IO ()
refuseControlParent bootPath = do
  found <- map fst <$> parentLineage (takeDirectory bootPath)
  boot <- H.readRegular 0x2000000 bootPath
  H.ensure (Guards.wordAt boot (Guards.changeAddress controlMarker) == 0 && not (any ("control-sd.json" `isSuffixOf`) found)) "the parent is a control image"

-- | The last word of the resident loader's section, zero in every other image.
controlMarker :: Guards.Change
controlMarker = Guards.Change (loaderLimit - 4) 0 0x4c525443

-- | An emulator image: @elfPath@ is `//replacement/ui_interface`'s link.
stageColdUiInterface :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUiInterface elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf linked)
  stageColdChanges "cold-ui-interface-control-sd.json" TwinKeepsParent ["elf_sha256" .= sha linked]
    (fmap ((,) [] . (controlMarker :)) . UiUnits.interfaceChanges elf) bootPath sysPath twinPath

-- | Places the settings on the card above the interface, @uiPath@, which they also run without: then @uiPath@ is absent.
stageColdSettings :: Maybe FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdSettings uiPath elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf linked)
  ui <- mapM (H.readRegular 0x100000) uiPath
  interface <- mapM (checked . E.parseElf) ui
  let changesOf parent = do
        below <- maybe (Right []) (`UiUnits.interfaceChanges` parent) interface
        above <- UiUnits.settingsChanges elf (InPlace.applyChanges parent below)
        let words' = M.fromList [(Guards.changeAddress c, Guards.changeNew c) | c <- below ++ above]
        -- The unit fills the copy of C's record that stock appends to the NAND from.
        Guards.guardsHeld (InPlace.applyChanges (InPlace.applyChanges parent below) above)
        Right [Guards.Change at old new | (at, new) <- M.toAscList words', let old = Guards.wordAt parent at, old /= new]
  stageColdChanges "cold-settings-control-sd.json" TwinKeepsParent ["elf_sha256" .= sha linked, "interface_elf_sha256" .= fmap sha ui]
    (fmap ((,) [] . (controlMarker :)) . changesOf) bootPath sysPath twinPath

-- | The photo's file: numbering, file machine, EXIF writer, next name and save facade, in that order after the parent's numbering.
stageColdPhotoFile :: FilePath -> FilePath -> FilePath -> [FilePath] -> FilePath -> FilePath -> FilePath -> IO ()
stageColdPhotoFile image4Path image5Path plainPath linkPaths bootPath sysPath twinPath = do
  stock <- pictureStock image4Path image5Path plainPath
  inputs <- mapM (H.readRegular 0x1000000) linkPaths
  elves <- mapM (checked . E.parseElf) inputs
  links <- case elves of
    [before, numbering, machine, exif, name, facade] -> pure (PictureUnits.SaveLinks before numbering machine exif name facade)
    _ -> H.failH "the file takes six links"
  stageInPlace "cold-photo-file-sd.json" ["elf_sha256" .= map sha inputs] (PictureUnits.saveChanges stock links) bootPath sysPath twinPath

-- | The first word of `//replacement/development_drivers`' first body: stock's drivers give no answer that development could read.
developmentDrivers :: (Word32, Word32)
developmentDrivers = (0x00674a4c, 0xe92d48f0)

-- | The photo's development over an image that holds its file and the register drivers. @facadePath@ is that image's save facade.
stageColdDevelopment :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdDevelopment image4Path image5Path plainPath facadePath elfPath entriesPath bootPath sysPath twinPath = do
  stock <- pictureStock image4Path image5Path plainPath
  facade <- H.readRegular 0x1000000 facadePath >>= checked . E.parseElf
  linked <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf linked)
  table <- H.readRegular 0x100000 entriesPath
  entries <- checked (PictureUnits.parseEntries table)
  stageInPlace "cold-development-sd.json" ["elf_sha256" .= sha linked, "entries_sha256" .= sha table, "entries" .= length entries]
    (\parent -> if Guards.wordAt parent (fst developmentDrivers) == snd developmentDrivers then PictureUnits.developmentChanges stock facade elf entries parent
      else Left "the parent does not hold development's register drivers") bootPath sysPath twinPath

pictureStock :: FilePath -> FilePath -> FilePath -> IO PictureUnits.StockCode
pictureStock image4Path image5Path plainPath = PictureUnits.StockCode <$> canonicalImage4 image4Path <*> canonicalImage5 image5Path <*> canonicalPlain plainPath
-- | The shot sequence on a parent with ROOT1's traps, Root's answer for the next picture, the next name's check and a fault path with the limits of `xm1_witness_limits`.
-- With @control@ the result is marked as no parent for a later stage.
stagePictureWatch :: Bool -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stagePictureWatch control image5Path elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf linked)
  image5 <- H.readRegular 0x1000000 image5Path
  let image5Base = 0xbf1a00
      stock at = B.take 4 (B.drop (fromIntegral (at - image5Base)) image5)
      starts = [E.sectionAddress s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
      entries = [0xdcb6c0, 0xe00aac] ++ [0xe3bf34, 0xe3bf38 .. 0xe3c0ac]
      retired = [row | (start, row) <- [(0xe1357c, "0xe1357c 0xe1399c\n"), (0xe139b0, "0xe139b0 0xe14268\n"), (0xe1557c, "0xe1557c 0xe15a3c\n"), (0xe16d34, "0xe16d34 0xe171ec\n"), (0xe17c58, "0xe17c58 0xe17f70\n"), (0xe195a0, "0xe195a0 0xe198b4\n"), (0xe1b410, "0xe1b410 0xe1bac4\n")], start `elem` starts]
      traps = B.concat (replicate ((0xf9c740 - 0xf99ad0) `div` 4) (U.putWord32 InPlace.bothTrap))
      -- `xm1_trace_wire::next_shot::ADDRESS`. Root loads it from a literal.
      nextShot = 0xbf19a8
      rootImage = [0xb3e000, 0xb3e004 .. nextShot - 4]
      -- xm1_witness_limits::STAGED_MARKER
      limitsMarker = 0x534d494c
      changesOf boot = do
        let stagedLimits = [Guards.wordAt boot at | at <- [0xb287e4, 0xb287e8 .. 0xb287f4]]
        unless (any ((== nextShot) . Guards.wordAt boot) rootImage) (Left "the parent's Root gives no answer for the next picture")
        when (Guards.wordAt boot 0xf08f00 == InPlace.bothTrap) (Left "the parent has no answer whether the next name is free")
        unless (stagedLimits == [limitsMarker, 6000, 6000, 1500, 200]) (Left "the parent's fault path does not state the limits this unit was made for")
        old <- InPlace.trapsOver [(image5Base, image5)] (concat retired)
        placed <- InPlace.linkedInto elf (InPlace.Placed 0xf99ad0 traps traps : [InPlace.Placed at (stock at) (stock at) | at <- entries] ++ old)
        InPlace.placeOver placed boot
  H.ensure (all (`elem` starts) [0xdcb6c0, 0xe00aac, 0xe3bf44, 0xf9c720]) "the link has no receive call, notice entry, request handler or restart word"
  let marked = if control then (controlMarker :) else id
  stageInPlace (if control then "picture-watch-control-sd.json" else "picture-watch-sd.json") ["elf_sha256" .= sha linked]
    (fmap marked . changesOf) bootPath sysPath twinPath

-- | Places the drawing measurement, @elfPath@ `//replacement/ui_measure`'s link, over the one image it was checked on.
stageColdUiMeasure :: UiUnits.StripUse -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUiMeasure use elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf linked)
  parent <- H.readRegular 0x2000000 bootPath
  H.ensure (sha parent == uiMeasureParent) "the parent is not the measurement's pinned image"
  let changes = UiUnits.measureChanges use elf
      fields = ["elf_sha256" .= sha linked]
  case use of
    UiUnits.StripClear -> stageInPlace "cold-ui-measure-sd.json" fields changes bootPath sysPath twinPath
    UiUnits.StripInUse -> stageInPlace "cold-ui-measure-control-sd.json" fields (fmap (controlMarker :) . changes) bootPath sysPath twinPath

-- | Traps over Root's retired stock functions (`retired-root-code.tsv`). @links@ are the parent's own links; a reference
-- that stock makes at the same place passes. Refused: a parent whose core 1 has no owned fault report.
stageColdRootTraps :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
stageColdRootTraps datPath analysis piecesPath bootPath sysPath twinPath links = do
  requireCore1Witness bootPath
  stageTraps "cold-root-traps-sd.json" "root-retired" [] [] (const (Right [])) Right (const (Right [])) datPath analysis piecesPath bootPath sysPath twinPath links

-- | Closes Wi-Fi and the search database: traps over their stock code (`closed-stock-code.tsv`) with the refusals of
-- `//replacement/closed_requests` in it, their tasks' constructors left out, and the loader's end before their range.
-- Refused: a parent without the traps over Root's old code.
stageColdClosedRequests :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
stageColdClosedRequests datPath analysis piecesPath elfPath bootPath sysPath twinPath links = do
  linked <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf linked)
  receipts <- map fst <$> parentLineage (takeDirectory bootPath)
  H.ensure (any ("cold-root-traps-sd.json" `isSuffixOf`) receipts) "no receipt of the parent names the traps over Root's old code"
  requireCore1Witness bootPath
  stageTraps "cold-closed-requests-sd.json" "closed-stock" ["elf_sha256" .= sha linked] [] (const (Right [])) (InPlace.linkedInto elf) InPlace.closedStart datPath analysis piecesPath bootPath sysPath twinPath links

-- | The steady live view over an image whose closed requests are trapped.
stageColdLiveView :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdLiveView image5Path elfPath bootPath sysPath twinPath = do
  image5 <- canonicalImage5 image5Path
  input <- H.readRegular 0x1000000 elfPath
  placed <- checked (E.parseElf input >>= InPlace.liveViewPlaced image5)
  receipts <- map fst <$> parentLineage (takeDirectory bootPath)
  H.ensure (any ("cold-closed-requests-sd.json" `isSuffixOf`) receipts) "no receipt of the parent names the closed requests"
  stageInPlace "cold-live-view-sd.json" (("elf_sha256" .= sha input) : placedFields placed) (InPlace.placeOver placed) bootPath sysPath twinPath

-- | The interface for the camera. The digest is the caller's, against a wrong file. Refused besides: a control image, one
-- whose core 1 has no owned fault report, and one that takes no pictures on a camera.
stageColdUiInterfaceCamera :: String -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdUiInterfaceCamera parentDigest elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf linked)
  parent <- H.readRegular 0x2000000 bootPath
  H.ensure (sha parent == parentDigest) "the parent is not the one with the given digest"
  requireCore1Witness bootPath
  H.ensure (UiUnits.capture parent `elem` map Just [UiUnits.StockCapture, UiUnits.OwnedCapture]) "the parent takes no pictures on a camera"
  stageInPlace "cold-ui-interface-sd.json" ["elf_sha256" .= sha linked] (UiUnits.interfaceChanges elf) bootPath sysPath twinPath

-- | The interface (`stageColdUiInterface`) and traps over the code of stock's screens that nothing enters while it is up
-- (`closed-stock-interface.tsv`). Refused: a new reference into them from the parent or the interface.
stageColdUiInterfaceTraps :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
stageColdUiInterfaceTraps datPath analysis piecesPath elfPath bootPath sysPath twinPath links = do
  linked <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf linked)
  let glyphs = [(E.sectionAddress s, E.sectionAddress s + E.sectionSize s) | s <- E.elfSections elf, E.sectionName s == ".faces"]
  stageTraps "cold-ui-interface-traps-control-sd.json" "closed-interface" ["elf_sha256" .= sha linked] glyphs (fmap (controlMarker :) . UiUnits.interfaceChanges elf)
    Right (const (Right [])) datPath analysis piecesPath bootPath sysPath twinPath (elfPath : links)

-- | Refused: a parent on which a trap that core 1 fetches would report nothing. The emulator needs no report.
requireCore1Witness :: FilePath -> IO ()
requireCore1Witness bootPath = do
  receipts <- parentLineage (takeDirectory bootPath)
  H.ensure (or ["witness-core1" `elem` units | (_, bytes) <- receipts, Right (LinkedUnits units) <- [eitherDecodeStrict' bytes]]) "no receipt of the parent names core 1's witness"

-- | Traps over a list of stock code. @glyphs@ are places that hold no address. @first@ is what changes in the parent
-- before it, @fill@ what is linked into it, and @besides@ what changes from stock's plain image.
stageTraps :: FilePath -> String -> [Pair] -> [(Word32, Word32)] -> (B.ByteString -> Either String [Guards.Change]) -> ([InPlace.Placed] -> Either String [InPlace.Placed]) -> (B.ByteString -> Either String [Guards.Change])
  -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
stageTraps reportName runName fields glyphs first fill besides datPath analysis piecesPath bootPath sysPath twinPath links = do
  (_, stock) <- settingsStock datPath analysis
  pieces <- H.readRegular 0x10000 piecesPath
  let images = [(label, base, bytes) | (label, base, bytes) <- Settings.stockImages stock, label `elem` [Property.ScanImage4, Property.ScanImage5, Property.ScanPlain]]
  placed <- checked (InPlace.trapsOver [(base, bytes) | (_, base, bytes) <- images] (C.unpack pieces) >>= fill)
  others <- checked (besides (head' [bytes | (Property.ScanPlain, _, bytes) <- images]))
  elves <- mapM (H.readRegular 0x4000000) links
  parsed <- mapM (checked . E.parseElf) elves
  let runs = InPlace.trapRuns placed
      starts = M.fromList runs
      member at = maybe False ((at <) . snd) (M.lookupLE at starts)
      spans = [Property.Carrier (Property.GuestAddress (minimum (map fst held))) (Property.GuestAddress (maximum (map snd held))) | held <- [filter ((< 0xaca400) . fst) runs, filter ((>= 0xaca400) . fst) runs], not (null held)]
      changesOf boot = case [at | Guards.Change at old _ <- others, Guards.wordAt boot at /= old] of
        at : _ -> Left ("the parent is not stock at 0x" ++ showHex at "")
        [] -> do
          before <- first boot
          let image = InPlace.applyChanges boot before
              known = foldMap (`Settings.heldCodeMap` image) parsed
          traps <- placeUnreferenced (Settings.newReferencesInto spans member [] known stock . withoutGlyphs) placed image
          pure (before ++ traps ++ others)
  -- One row per trap word would take the receipt past what the next stage reads.
  stageInPlaceListed (filter (not . member . Guards.changeAddress)) reportName
    (fields ++ [ "pieces_sha256" .= sha pieces, "link_sha256" .= map sha elves
    , "runs" .= [object ["name" .= runName, "start" .= start, "end" .= end] | (start, end) <- runs] ])
    changesOf bootPath sysPath twinPath
  where
    head' = foldr const B.empty
    withoutGlyphs boot = foldr blank boot glyphs
    blank (start, end) boot = B.concat [B.take (fromIntegral start) boot, B.replicate (fromIntegral (end - start)) 0, B.drop (fromIntegral end) boot]

-- | The units a domain B receipt links.
newtype LinkedUnits = LinkedUnits [String]
instance FromJSON LinkedUnits where
  parseJSON = withObject "receipt" $ \o -> LinkedUnits <$> (o .: "links" >>= mapM (withObject "link" (.: "unit")))

-- | The rung below in the fourth composition, `FaultPath/bundles/calc5-171e3204`.
uiMeasureParent :: String
uiMeasureParent = "171e3204a95154464426204f714d7a427b5b887ed821bdca8c406a08cb4b0f96"

-- | Places the owned property service over the getter's and setter's retired bodies, trapped where it leaves them empty.
-- @prefix@ names its linked `.bin`, `.symbols` and `.elf`, @thumbLink@ the parent's links that hold Thumb code.
stageColdProperty :: FilePath -> FilePath -> FilePath -> [FilePath] -> FilePath -> FilePath -> FilePath -> IO ()
stageColdProperty datPath analysis prefix thumbLink bootPath sysPath twinPath = do
  (dat, stock) <- settingsStock datPath analysis
  linked <- H.readRegular (Property.carrierBytes Property.stage4Carrier) (prefix ++ ".bin")
  symbols <- H.readRegular 0x10000 (prefix ++ ".symbols")
  elf <- H.readRegular 0x1000000 (prefix ++ ".elf")
  let image which = case [bytes | (label, _, bytes) <- Settings.stockImages stock, label == which] of
        [bytes] -> pure bytes
        _ -> H.failH "a stock image is missing"
      admitted' = either (H.failH . show) pure
  [loaderA, loaderB, image5, plain, image2] <- mapM image [Property.ScanLoaderA, Property.ScanLoaderB, Property.ScanImage5, Property.ScanPlain, Property.ScanImage2]
  source <- admitted' (Property.canonicalSource dat (Settings.stockImage4 stock) loaderA loaderB image5 plain image2)
  artifact <- admitted' (Property.derivePublicArtifact Property.ProductionArtifact (Property.sourceProperties source) Property.stage4Carrier (Property.ArtifactInput linked symbols elf))
  staged <- admitted' (Property.stageNativeImage4 Property.AdmittedRetirement source artifact)
  placed <- checked (Settings.propertyPlaced (Settings.stockImage4 stock) (Property.stagedBytes staged) symbols)
  (known, linkField) <- codeMapOf thumbLink bootPath
  stageInPlace "cold-property-sd.json" (("linked_sha256" .= sha linked) : linkField : placedFields placed)
    (placeUnreferenced (Settings.propertyReferences known stock) placed) bootPath sysPath twinPath

-- | Places the owned record store over stock's record service and its retired RAM.
stageColdRecords :: FilePath -> FilePath -> FilePath -> [FilePath] -> FilePath -> FilePath -> FilePath -> IO ()
stageColdRecords datPath analysis prefix thumbLink bootPath sysPath twinPath = do
  (_, stock) <- settingsStock datPath analysis
  linked <- H.readRegular 0x1e60 (prefix ++ ".bin")
  symbols <- H.readRegular 0x10000 (prefix ++ ".symbols")
  elf <- H.readRegular 0x1000000 (prefix ++ ".elf") >>= checked . E.parseElf
  placed <- checked (Settings.recordsPlaced (Settings.stockImage4 stock) linked symbols
    [(E.sectionAddress s, E.sectionAddress s + E.sectionSize s) | s <- E.elfSections elf, E.sectionAllocated s])
  (known, linkField) <- codeMapOf thumbLink bootPath
  stageInPlace "cold-record-store-sd.json" (("linked_sha256" .= sha linked) : linkField : placedFields placed)
    (placeUnreferenced (Settings.recordReferences known stock) placed) bootPath sysPath twinPath

codeMapOf :: [FilePath] -> FilePath -> IO (Settings.CodeMap, Pair)
codeMapOf links bootPath = do
  parent <- H.readRegular 0x2000000 bootPath
  elves <- mapM (H.readRegular 0x4000000) links
  known <- forM elves (\elf -> checked (E.parseElf elf >>= (`Settings.codeMap` parent)))
  pure (mconcat known, "thumb_link_sha256" .= map sha elves)

-- | Places the owned SD sector read. The report declares its extents retired and the code in them occupied.
stageColdCardRead :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdCardRead datPath analysis elfPath bootPath sysPath twinPath = do
  refuseControlParent bootPath
  (_, stock) <- settingsStock datPath analysis
  input <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf input)
  (placed, occupied) <- checked (InPlace.cardReadPlaced (Settings.stockImage4 stock) elf)
  stageColdChanges "cold-card-read-sd.json" TwinKeepsParent
    [ "elf_sha256" .= sha input
    , "runs" .= [object ["name" .= ("card-read" :: String), "start" .= low, "end" .= high] | (low, high) <- InPlace.cardReadExtents] ]
    (\parent -> do
      changes <- placeUnreferenced (Settings.cardReadReferences mempty stock) placed parent
      Guards.guardsHeld (InPlace.applyChanges parent changes)
      pure (occupied, changes))
    bootPath sysPath twinPath

-- | Puts the sector read and write (`//replacement/card_host:card-host-image`) over the read alone and stock's write.
stageColdCardWrite :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdCardWrite datPath analysis readPath elfPath bootPath sysPath twinPath = do
  refuseControlParent bootPath
  (_, stock) <- settingsStock datPath analysis
  [readInput, input] <- mapM (H.readRegular 0x100000) [readPath, elfPath]
  readElf <- checked (E.parseElf readInput)
  elf <- checked (E.parseElf input)
  (placed, occupied) <- checked (InPlace.cardHostPlaced (Settings.stockImage4 stock) readElf elf)
  let (low, high) = InPlace.cardWriteExtent
  stageColdChanges "cold-card-write-sd.json" TwinKeepsParent
    [ "elf_sha256" .= sha input, "read_elf_sha256" .= sha readInput
    , "runs" .= [object ["name" .= ("card-write" :: String), "start" .= low, "end" .= high]] ]
    (\parent -> do
      changes <- placeUnreferenced (\boot -> Settings.cardReadReferences mempty stock boot ++ Settings.cardWriteReferences mempty stock boot) placed parent
      Guards.guardsHeld (InPlace.applyChanges parent changes)
      pure (occupied, changes))
    bootPath sysPath twinPath

-- | Puts the relinked render unit over the old link. @oldPrefix@ and @newPrefix@ name `.bin`, `.symbols` and `.elf` files.
stageColdRenderUpdate :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdRenderUpdate datPath analysis oldPrefix newPrefix bootPath sysPath twinPath = do
  (_, stock) <- settingsStock datPath analysis
  oldElf <- H.readRegular 0x1000000 (oldPrefix ++ ".elf")
  newElf <- H.readRegular 0x1000000 (newPrefix ++ ".elf")
  H.ensure (sha oldElf == "eb0040ce3d068047aad5b23214a260f687aa49f7d4d2df8c504335fe843556b0") "the old render link is not the one the images since K6T hold"
  let link prefix = RenderUpdate.RenderLink <$> H.readRegular 0x40000 (prefix ++ ".bin") <*> H.readRegular 0x400000 (prefix ++ ".symbols")
  old <- link oldPrefix
  new <- link newPrefix
  parent <- H.readRegular 0x2000000 bootPath
  unit <- checked (RenderUpdate.updateRender stock old new parent)
  H.ensure ([sha (RenderUpdate.linkBody new), sha (RenderUpdate.linkSymbols new), sha newElf] ==
    [ "3f9b4abf04f2e23244bad3a0a94739ad6d193cf6ab1cc7edfa3b7570aea2448d", "232978c4a1330a9994f7af60b1257221ec8460a3596ab2ea087a5c686c2624ff"
    , "fa118c04cd15d54532cc9178faeec50782a9cf9ccb48c26487274e766372e496" ]) "the new render link is not the reviewed one"
  let (start, end) = RenderUpdate.updateExtent unit
  stageInPlace "cold-render-update-sd.json"
    [ "elf_sha256" .= sha newElf, "parent_elf_sha256" .= sha oldElf, "body_sha256" .= sha (RenderUpdate.linkBody new), "symbols_sha256" .= sha (RenderUpdate.linkSymbols new)
    , "unit_start" .= start, "unit_end" .= end, "code_growth" .= RenderUpdate.updateGrowth unit
    , "resized" .= [object ["symbol" .= name, "old_bytes" .= was, "bytes" .= is] | (name, was, is) <- RenderUpdate.updateResized unit]
    , "added" .= [object ["symbol" .= name, "bytes" .= size] | (name, size) <- RenderUpdate.updateAdded unit]
    , "publications" .= [object ["address" .= RenderUpdate.rowSite row, "old" .= RenderUpdate.rowOld row, "new" .= RenderUpdate.rowNew row] | row <- RenderUpdate.updateRows unit] ]
    (const (Right (RenderUpdate.updateChanges unit))) bootPath sysPath twinPath

-- | `InPlace.placeOver`, refused when the parent refers into the retired regions where stock does not.
placeUnreferenced :: (B.ByteString -> [String]) -> [InPlace.Placed] -> B.ByteString -> Either String [Guards.Change]
placeUnreferenced references placed parent = case references parent of
  [] -> InPlace.placeOver placed parent
  found -> Left ("the parent refers into the retired regions:\n" ++ unlines (take 20 found))

-- | The update container and the images under the analysis directory.
settingsStock :: FilePath -> FilePath -> IO (B.ByteString, Settings.Stock)
settingsStock datPath analysis = do
  dat <- H.readRegular 0x4000000 datPath
  images <- forM
    [ (Property.ScanLoaderA, 0x40000, "decode/loader-40000.bin"), (Property.ScanLoaderB, 0xd0000, "decode/loader-d0000.bin")
    , (Property.ScanImage2, 0x130000, "filmsim/id2-00130000.bin"), (Property.ScanImage4, 0x61c400, "lz/id4-0061c400.bin")
    , (Property.ScanImage5, 0xbf1a00, "lz/id5-00bf1a00.bin"), (Property.ScanPlain, 0x1100000, "decode/img6-01100000.bin") ]
    (\(label, base, name) -> (,,) label base <$> H.readRegular 0x800000 (analysis </> name))
  image4 <- canonicalImage4 (analysis </> "lz/id4-0061c400.bin")
  pure (dat, Settings.Stock image4 images)

canonicalImage4 :: FilePath -> IO B.ByteString
canonicalImage4 path = do
  image4 <- H.readRegular 0x300000 path
  image4 <$ H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16") "the stage requires canonical stock image 4"

canonicalLoader :: String -> FilePath -> IO B.ByteString
canonicalLoader expected path = do
  loader <- H.readRegular 0x10000 path
  loader <$ H.ensure (sha loader == expected) "the stage requires the canonical stock loader"

canonicalImage5 :: FilePath -> IO B.ByteString
canonicalImage5 path = do
  image5 <- H.readRegular 0x600000 path
  image5 <$ H.ensure (sha image5 == "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a") "the stage requires canonical stock image 5"

canonicalPlain :: FilePath -> IO B.ByteString
canonicalPlain path = do
  plain <- H.readRegular 0x1000000 path
  plain <$ H.ensure (sha plain == "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d") "the stage requires the canonical plain image"

-- | Publishes mediamsg routing, already linked in the parent's file service, and turns that link's two spins into owned
-- panics; one uses the stock routing body the entry retires. The changed ELF goes beside the image.
stageColdMediaRoute :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdMediaRoute image4Path elfPath bootPath sysPath twinPath = do
  image4 <- canonicalImage4 image4Path
  input <- H.readRegular 0x800000 elfPath
  elf <- checked (E.parseElf input)
  let cut which = FS.bindColdFileService input >>= FS.selectFileServiceCut which
      code = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionExecutable s, E.sectionSize s > 0]
      bytesOf s = B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) input)
      fileOffset at = [fromIntegral (E.sectionOffset s + at - E.sectionAddress s) | s <- code, at >= E.sectionAddress s, at < E.sectionAddress s + E.sectionSize s]
  whole <- checked (cut FS.WholeFileServiceJournal)
  published <- checked (cut FS.WholeFileServiceJournalTail)
  route <- checked (cut FS.MediaRouteEntry)
  let (routing, routingEnd) = InPlace.routingBody
      FS.Span bodyStart _ = FS.coldBody whole
      loops = [at | s <- code, E.sectionAddress s >= bodyStart, at <- InPlace.spins (E.sectionAddress s) (bytesOf s)]
      changesOf parent = do
        if holdsFileService parent whole then Right () else Left "the parent bank does not hold this file service link"
        -- RT1's helper check runs from the media task's entry and then enters the task.
        let hooked pc = pc == Check.runAddress Check.MediaHook && Guards.jump pc (Check.runAddress Check.Check) == Right (U.word32At parent (fromIntegral pc))
        case [pc | FS.Span pc bytes <- FS.coldRetired published, atOffset parent pc 4 /= bytes, not (hooked pc)] of
          [] -> Right ()
          missing -> Left ("the parent does not publish the link's entries at " ++ unwords [showHex pc "" | pc <- missing])
        InPlace.keepsStock [(routing, atOffset image4 (routing - 0x61c400) (fromIntegral (routingEnd - routing)))] parent
        stops <- concat <$> mapM (InPlace.serviceStops (routing + 4) parent) loops
        Right ([Guards.Change pc (U.word32At parent (fromIntegral pc)) (U.word32At bytes 0) | FS.Span pc bytes <- FS.coldRetired route] ++ stops)
  bound <- H.readRegular 0x2000000 bootPath >>= checked . changesOf
  let patched = foldl (\bytes (offset, word) -> B.take offset bytes <> U.putWord32 word <> B.drop (offset + 4) bytes) input
        [(offset, Guards.changeNew c) | c <- bound, Guards.changeAddress c >= bodyStart, offset <- fileOffset (Guards.changeAddress c)]
  stageApp1 "cold-media-route-sd.json" ["elf_sha256" .= sha patched, "parent_elf_sha256" .= sha input] image4 changesOf bootPath sysPath twinPath
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "cold-file-service.elf") patched

-- | Places the DCF numbering over its stock extents.
stageColdNumbering :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdNumbering image4Path elfPath symbolsPath bootPath sysPath twinPath = do
  image4 <- canonicalImage4 image4Path
  input <- H.readRegular 0x100000 elfPath
  symbols <- H.readRegular 0x100000 symbolsPath
  elf <- checked (E.parseElf input)
  placed <- checked (InPlace.numberingPlaced image4 elf symbols)
  stageApp1 "cold-numbering-sd.json" (("elf_sha256" .= sha input) : placedFields placed) image4 (InPlace.placeOver placed) bootPath sysPath twinPath

-- | Places the playback machines over their stock extents and table rows.
stageColdMachines :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdMachines image4Path plainPath unitPath elfPath bootPath sysPath twinPath = do
  image4 <- canonicalImage4 image4Path
  plain <- canonicalPlain plainPath
  unit <- H.readRegular 0x100000 unitPath >>= checked . Overlay.parseUnit
  input <- H.readRegular 0x100000 elfPath
  elf <- checked (E.parseElf input)
  placed <- checked (InPlace.playbackPlaced plain unit elf)
  stageApp1 "cold-machines-sd.json" (("elf_sha256" .= sha input) : placedFields placed) image4 (InPlace.placeOver placed) bootPath sysPath twinPath

placedFields :: [InPlace.Placed] -> [Pair]
placedFields placed =
  [ "extents" .= [[start, start + fromIntegral (B.length owned)] | InPlace.Placed start _ owned <- placed, B.length owned > 4]
  , "rows" .= length [() | InPlace.Placed _ _ owned <- placed, B.length owned == 4] ]

-- | Arms the witness's core-1 step (`replacement/witness/witness-spin.ld` `.step_gate` and `.step_hook`): domain B's
-- line-32 callback return branches to the gate, and core 0's `FLAGS` take `CORE1_STEP`.
stageColdCore1Step :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdCore1Step prefix bootPath sysPath twinPath = do
  gate <- H.readRegular 0x18 (prefix ++ "-step-gate.bin")
  hook <- H.readRegular 4 (prefix ++ "-step-hook.bin")
  let gateAt = 0x4b500
      flagsAt = witnessBlock + 12
      flags = witnessConfiguration !! 1
  stageColdChanges "cold-core1-step-sd.json" TwinKeepsParent [] (\parent -> do
    stepWord <- branch Jump witnessTickB gateAt
    let word at = U.word32At parent (fromIntegral at)
        rows = [(gateAt + fromIntegral at, trapFill, U.word32At gate at) | at <- [0, 4 .. B.length gate - 4]]
          ++ [(witnessTickB, popReturn, U.word32At hook 0), (flagsAt, flags, flags .|. 8)]
    occupied <- Placement.checkWitnessPatches parent [(gateAt, gate), (witnessTickB, hook)]
    if B.length gate == 0x18 && U.word32At hook 0 == stepWord && word witnessBlock == witnessMagic && and [word at == old | (at, old, _) <- rows]
      then pure (occupied, [Guards.Change at old new | (at, old, new) <- rows])
      else Left "the parent does not hold the unarmed witness and the step's preimages") bootPath sysPath twinPath

-- | The resident loader's section: its base, the end of the body it replaces, and the next unit's base.
loaderStart, loaderParentEnd, loaderLimit :: Word32
loaderStart = 0xacaa00
loaderParentEnd = 0xacf34c
loaderLimit = 0xad3300

-- | Stock's loader entries, where the replaced loader's branch at each leads, and the symbol of its successor.
loaderEntries :: [(Word32, Word32, String)]
loaderEntries = [(0x73ac74, 0xacd04c, "xm1_loading_startup"), (0x73ac94, 0xaccda4, "xm1_loading_legacy_request"), (0x73aca4, 0xaccb80, "xm1_loading_legacy_cancel")]

stockLoaderEntry :: B.ByteString
stockLoaderEntry = U.putWord32 0xe92d4800

ensureStockLoader :: B.ByteString -> IO ()
ensureStockLoader image = H.ensure (sha (atOffset image 0x73b028 0x738) == "7fbd8608f639ba0aa5e1bfcb1cf7972211684cf1ced85b46da36464dcd1b5054")
  "stock's loader is not whole in the parent"

-- | The record's build id: a CRC over the parent's id and the entry words that tell the image from it.
buildIdChange :: B.ByteString -> [(Word32, B.ByteString)] -> (Word32, B.ByteString, B.ByteString)
buildIdChange parent rows = (at, prior, U.putWord32 (R.crc32 (B.concat (prior : concat [[U.putWord32 pc, word] | (pc, word) <- rows]))))
  where
    at = Layout.imageBase + 16
    prior = atOffset parent at 4

-- | A composition's stock role with stock's loader entries, written as `all-stock-ffboot.bin`: stock at every entry
-- APP1a's stages or the loader they replace take. Whatever else that stock role owns stays owned.
writeAllStock :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
writeAllStock image4Path plainPath unitPath twinPath = do
  image4 <- canonicalImage4 image4Path
  plain <- canonicalPlain plainPath
  unit <- H.readRegular 0x100000 unitPath >>= checked . Overlay.parseUnit
  twin <- H.readRegular 0x2000000 twinPath
  ensureStockLoader twin
  checked (InPlace.keepsStock (InPlace.stockSpans image4 plain unit) twin)
  refuseControlParent twinPath
  manifest <- B.readFile (takeDirectory twinPath </> "cold-display-sd.json") >>= checked . eitherDecodeStrict'
  H.ensure (KM.lookup "stock_role_ffboot_sha256" manifest == Just (toJSON (sha twin))) "the image is not its directory's recorded stock role"
  changes <- forM loaderEntries $ \(pc, old, _) -> do
    word <- checked (branch Jump pc old)
    pure (pc, U.putWord32 word, stockLoaderEntry)
  allStock <- composeChanges twin (buildIdChange twin [(pc, word) | (pc, _, word) <- changes] : changes)
  _ <- checked (Charger.prove allStock)
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "all-stock-ffboot.bin") allStock
  putStrLn ("all_stock_ffboot_sha256 " ++ sha allStock)

-- | The resident loader linked at @prefix@ in place of the one K6T, KD1 and KD2 carry. The stock-role twin has the same
-- body with stock's constructor, request and wait at their entries, and its own build id.
stageColdLoader :: FilePath -> FilePath -> FilePath -> IO ()
stageColdLoader bootPath sysPath prefix = do
  refuseControlParent bootPath
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  flat <- H.readRegular 0x10000 (prefix ++ ".bin")
  names <- H.readRegular 0x400000 (prefix ++ ".symbols")
  symbols <- checked (F.parseSymbols names)
  let address name = F.symbolAddress <$> checked (F.lookupSymbol symbols name)
      header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorId = U.word32At header 16
      bss = R.Bss (U.word32At header 20) (U.word32At header 24)
      bytesOf boot from to = atOffset boot from (fromIntegral (to - from))
  linked <- address "__resident_body_start"
  end <- address "__resident_body_end"
  bssStart <- address "__resident_bss_start"
  bssEnd <- address "__resident_bss_end"
  receipt <- (,) <$> address "__resident_boundary_receipt_start" <*> address "__resident_boundary_receipt_end"
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  H.ensure (isLeft (F.lookupSymbol symbols "xm1_resident_wait_control")) "the loader's wait controls cannot be staged"
  H.ensure (linked == loaderStart && toInteger end == toInteger linked + toInteger (B.length flat) && end <= bssStart && bssStart < bssEnd
    && loaderParentEnd <= end && bssEnd <= loaderLimit) "the loader is not linked at its section"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) bss (bytesOf parent first priorEnd))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "the parent's record differs from its CRC or bounds"
  H.ensure (loaderLimit <= priorEnd && sha (bytesOf parent loaderStart loaderParentEnd) == "f53b1e5c9c3f6fce7e8f268f2a9bda30525c309ccbf5733c797102ef9d8632b7")
    "the parent does not carry the loader this replaces"
  H.ensure (B.all (== 0) (bytesOf parent loaderParentEnd loaderLimit)) "the loader's section is not clear above the parent's body"
  ensureStockLoader parent
  rows <- forM loaderEntries $ \(pc, old, name) -> do
    word <- checked (branch Jump pc old)
    target <- address name
    H.ensure (atOffset parent pc 4 == U.putWord32 word) "a loader entry does not reach the parent's loader"
    H.ensure (target >= linked && target < end) "a loader entry leaves the linked body"
    entry <- checked (branch Jump pc target)
    pure (pc, U.putWord32 word, U.putWord32 entry)
  let section = flat <> B.replicate (fromIntegral (loaderLimit - end)) 0
      build = R.crc32 (B.concat (U.putWord32 priorId : flat : concat [[U.putWord32 pc, word] | (pc, _, word) <- rows]))
  H.ensure (build /= priorId) "the build id does not change"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) bss
    (B.concat [bytesOf parent first loaderStart, section, bytesOf parent loaderLimit priorEnd]))
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
  owned <- composeChanges parent (recordChange : rows)
  let stockRows = [(pc, old, stockLoaderEntry) | (pc, old, _) <- rows]
      (_, _, twinBuild) = buildIdChange owned [(pc, word) | (pc, _, word) <- stockRows]
      twinRecord = B.take 16 record <> twinBuild <> B.drop 20 record
  twin <- composeChanges parent ((Layout.imageBase, atOffset parent Layout.imageBase (B.length record), twinRecord) : stockRows)
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (bytesOf parent a b), "owned_sha256" .= sha (bytesOf owned a b)]
      window (low, high) = object ["start" .= low, "bytes" .= (high - low)]
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-loader-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "ffboot_sha256" .= sha owned
    , "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest, "build_id" .= build, "parent_build_id" .= priorId
    , "stock_role_build_id" .= U.word32At twinBuild 0, "unit_start" .= linked, "unit_end" .= end, "unit_bss" .= [bssStart, bssEnd]
    , "body_sha256" .= sha flat, "symbols_sha256" .= sha names, "charger_callers" .= ownedCalls
    , "boundary_receipt" .= window receipt
    , "publications" .= [object ["address" .= pc, "old" .= U.word32At old 0, "new" .= U.word32At word 0, "stock_role" .= U.word32At stockLoaderEntry 0] | (pc, old, word) <- rows]
    , "changed_spans" .= map span' ((Layout.imageBase, first) : (loaderStart, end) : [(pc, pc + 4) | (pc, _, _) <- rows]) ])]

-- | Puts the separate Root image (`//replacement/saclac/root_image:root-image-fits-link`) in an owned FFBOOT whose bank
-- is clear above its body, and publishes a step's words. The bank's body then runs to its limit, so the loader copies
-- zeros where the image has none. The twin holds the image and none of the words.
stageColdRootImage :: RootImage.Step -> RootImage.ExitForm -> Maybe RootImage.Control -> FilePath -> FilePath -> FilePath -> IO ()
stageColdRootImage step form control bootPath sysPath prefix = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  flat <- H.readRegular 0x1000000 (prefix ++ ".bin")
  symbols <- H.readRegular 0x1000000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  let symbol name = F.symbolAddress <$> F.lookupSymbol symbols name
      header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorId = U.word32At header 16
      start = RootImage.imageStart
      limit = Layout.imageLimit
      zeros from to = B.replicate (fromIntegral (to - from)) 0
      bodyOf boot end = atOffset boot first (fromIntegral (end - first))
  linked <- checked (symbol "__root_start")
  end <- checked (symbol "__root_end")
  recordAt <- checked (symbol "XM1_ROOT_IMAGE_CRC")
  constants <- checked (symbol "__root_constants_end")
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  H.ensure (sha parent == RootImage.parentDigest) "the parent is not the pinned image"
  H.ensure (sha flat == RootImage.rootOneLinkDigest) "the link is not ROOT1's"
  H.ensure (linked == start && start < end && end <= recordAt && end .&. 3 == 0 && fromIntegral (end - start) <= B.length flat)
    "the image is not linked at the Root range"
  H.ensure (("root_record", recordAt, 0x44) `elem` RootImage.usbWindows) "the image's record is not in the USB read"
  fatal <- checked (symbol "xm1_root_fatal")
  H.ensure (start <= fatal && fatal < end && U.word32At flat (fromIntegral (fatal - start)) == 0xef57544e) "the image's fatal entry is not the shared panic's svc"
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) (R.Bss (U.word32At header 20) (U.word32At header 24)) (bodyOf parent priorEnd))
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "the parent's record differs from its CRC or bounds"
  H.ensure (priorEnd <= start && U.word32At header 24 <= start && B.all (== 0) (atOffset parent priorEnd (fromIntegral (limit - priorEnd))))
    "the bank is not clear above the parent's body"
  (occupied, plain) <- checked (RootImage.rootChanges step form symbol parent)
  (fill, replaced) <- maybe (pure ([], [])) (\which -> checked (RootImage.controlWords which symbol (U.word32At flat . fromIntegral . subtract start))) control
  let inImage at = start <= at && at < end
      image = foldl put (B.take (fromIntegral (end - start)) flat) [c | c <- replaced, inImage (Guards.changeAddress c)]
      put bytes c = let (before, after) = B.splitAt (fromIntegral (Guards.changeAddress c - start)) bytes in B.concat [before, U.putWord32 (Guards.changeNew c), B.drop 4 after]
      swapped = [(Guards.changeAddress c, Guards.changeNew c) | c <- replaced, not (inImage (Guards.changeAddress c))]
      changes = [c {Guards.changeNew = word} | c <- plain, let word = maybe (Guards.changeNew c) id (lookup (Guards.changeAddress c) swapped)]
        ++ [Guards.Change at (U.word32At parent (fromIntegral at)) word | (at, word) <- fill]
      words' = [(Guards.changeAddress c, U.putWord32 (Guards.changeOld c), U.putWord32 (Guards.changeNew c)) | c <- changes]
      build = R.crc32 (B.concat (U.putWord32 priorId : image : concat [[U.putWord32 at, new] | (at, _, new) <- words']))
      body = B.concat [bodyOf parent priorEnd, zeros priorEnd start, image, zeros end limit]
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first limit) (R.Bss limit limit) body)
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
  owned <- composeChanges parent (recordChange : words')
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
      sites = [(at, at + 4) | at <- map Guards.changeAddress changes, not (any (\(low, high) -> low <= at && at < high) occupied)]
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-root-image-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "step" .= show step, "exit_form" .= show form, "control" .= fmap show control
    , "parent_ffboot_sha256" .= sha parent, "ffboot_sha256" .= sha owned
    , "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "stock_role_build_id" .= build, "charger_callers" .= ownedCalls
    , "unit_start" .= start, "unit_end" .= end, "body_sha256" .= sha image, "bss" .= [limit, limit]
    , "patches" .= guardChangeRows changes
    , "occupied" .= [object ["start" .= low, "end" .= high] | (low, high) <- occupied]
    , "usb_windows" .= [object ["name" .= name, "start" .= at, "bytes" .= bytes] | (name, at, bytes) <- RootImage.usbWindows]
    -- The image's code and constants, which nothing writes. The record's first word is their CRC in RAM.
    , "loaded_range" .= object ["start" .= start, "bytes" .= (constants - start), "sha256" .= sha (B.take (fromIntegral (constants - start)) flat)
        , "crc32" .= R.crc32 (B.take (fromIntegral (constants - start)) flat)]
    , "changed_spans" .= map span' ((Layout.imageBase, Layout.imageBase + Layout.headerBytes) : (start, end) : occupied ++ sites) ])]

-- | KD4b: loader A's owned interrupt control over an image that holds KD4a.
stageColdPrimaryInterrupts :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdPrimaryInterrupts loaderPath bootPath sysPath linkPath = do
  stock <- H.readRegular 0x10000 loaderPath
  H.ensure (sha stock == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") "loader A is not the pinned 1.50 loader"
  bytes <- H.readRegular 0x4000000 linkPath
  link <- checked (DomainB.linked bytes)
  parent <- H.readRegular 0x2000000 bootPath
  made <- checked (PrimaryInterrupts.primaryInterruptChanges stock parent link)
  composed <- composeChanges parent [(Guards.changeAddress c, U.putWord32 (Guards.changeOld c), U.putWord32 (Guards.changeNew c)) | c <- DomainB.changesMade made]
  let stray = DomainB.strayReferences composed [(DomainB.InterruptControl, link)] (DomainB.replacedRuns made)
  H.ensure (null stray) ("words name the inside of a replaced run: " ++ unwords [showHex at ("->" ++ showHex to "") | (at, to) <- take 24 stray])
  stageColdChanges "cold-primary-interrupts-sd.json" TwinKeepsParent
    [ "link_sha256" .= sha bytes
    , "replaced" .= [object ["start" .= low, "end" .= high] | (_, (low, high)) <- DomainB.replacedRuns made] ]
    (\boot -> (,) [] . DomainB.changesMade <$> PrimaryInterrupts.primaryInterruptChanges stock boot link) bootPath sysPath bootPath

-- | `DomainB.domainBChanges`; the twin is the parent, whose domain A is owned. @links@ are `UNIT=ELF`, each unit once.
stageColdDomainB :: DomainB.Step -> FilePath -> FilePath -> FilePath -> [String] -> IO ()
stageColdDomainB step loaderPath bootPath sysPath links = do
  stock <- H.readRegular 0x10000 loaderPath
  H.ensure (sha stock == "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec") "loader B is not the pinned 1.50 loader"
  let units = concatMap DomainB.unitsOf [minBound .. step]
      named = [(name, drop 1 path) | (name, path) <- map (break (== '=')) links]
  H.ensure (sort (map fst named) == sort (map DomainB.unitName units)) ("the stage takes the links of " ++ unwords (map DomainB.unitName units))
  files <- forM units $ \unit -> do
    bytes <- H.readRegular 0x4000000 (fromMaybe "" (lookup (DomainB.unitName unit) named))
    link <- checked (either (Left . ((DomainB.unitName unit ++ ": ") ++)) Right (DomainB.linked bytes))
    pure (unit, sha bytes, link)
  let linked = [(unit, link) | (unit, _, link) <- files]
  parent <- H.readRegular 0x2000000 bootPath
  safety <- safetyReport (takeDirectory bootPath)
  made <- checked (DomainB.domainBChanges step safety stock parent linked)
  composed <- composeChanges parent [(Guards.changeAddress c, U.putWord32 (Guards.changeOld c), U.putWord32 (Guards.changeNew c)) | c <- DomainB.changesMade made]
  let stray = DomainB.strayReferences composed linked (DomainB.replacedRuns made)
      span' (unit, (low, high)) = object ["unit" .= DomainB.unitName unit, "start" .= low, "end" .= high]
  H.ensure (null stray) ("words name the inside of a replaced run: " ++ unwords [showHex at ("->" ++ showHex to "") | (at, to) <- take 24 stray])
  stageColdChanges "cold-domain-b-sd.json" TwinKeepsParent
    [ "step" .= show step
    -- Nothing in the image tests this: core 1 fetches from its bank before it could.
    , "preconditions" .= ["KD2's core-1 step succeeded on the body, and KD1's region reading there matches what the emulator shows before core 1's first bank fetch" :: String]
    , "links" .= [object ["unit" .= DomainB.unitName unit, "elf_sha256" .= digest] | (unit, digest, _) <- files]
    , "bodies" .= map span' (DomainB.bodies made), "replaced" .= map span' (DomainB.replacedRuns made) ]
    (\boot -> (,) [] . DomainB.changesMade <$> DomainB.domainBChanges step safety stock boot linked) bootPath sysPath bootPath

-- | The runs of the safety stage under the image in @directory@, from its lineage; none without the stage.
safetyReport :: FilePath -> IO [DomainB.SafetyRun]
safetyReport directory = do
  receipts <- parentLineage directory
  spans <- forM (nub [bytes | (name, bytes) <- receipts, "cold-idle-park-sd.json" `isSuffixOf` name]) $ \bytes ->
    checked (eitherDecodeStrict' bytes) :: IO ChangedSpans
  H.ensure (length spans <= 1) "the lineage has two reports of the safety stage"
  pure (concatMap (\(ChangedSpans rows) -> DomainB.safetyRuns rows) spans)

newtype ChangedSpans = ChangedSpans [((Word32, Word32), String)]

instance FromJSON ChangedSpans where
  parseJSON = withObject "stage report" $ \o -> do
    rows <- o .: "changed_spans"
    ChangedSpans <$> mapM (withObject "changed span" (\s -> (\start end digest -> ((start, end), digest)) <$> s .: "start" <*> s .: "end" <*> s .: "owned_sha256")) rows

-- | An image with ROOT1 whose Task 42 runs the Thumb soak. @prefix@ is ROOT1's link's.
stageRootSoak :: RootImage.SoakPace -> FilePath -> FilePath -> FilePath -> IO ()
stageRootSoak pace bootPath sysPath prefix = do
  flat <- H.readRegular 0x1000000 (prefix ++ ".bin")
  H.ensure (sha flat == RootImage.rootOneLinkDigest) "the link is not ROOT1's"
  symbols <- H.readRegular 0x1000000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  let symbol name = (\s -> (F.symbolAddress s, F.symbolSize s)) <$> F.lookupSymbol symbols name
  stageChangesControl "cold-root-soak-control-sd.json" (RootImage.soakStart pace symbol flat) bootPath sysPath

-- | Clears the test terminal's flag in the witness's block, so the image runs until the switch. The twin is the parent.
stageColdTerminalOff :: FilePath -> FilePath -> IO ()
stageColdTerminalOff bootPath sysPath =
  stageColdChanges "cold-terminal-off-sd.json" TwinKeepsParent [] (\boot -> do
    let at = witnessBlock + 0x0c
        flags = U.word32At boot (fromIntegral at)
    unless (flags .&. 4 /= 0) (Left "the image has no test terminal armed")
    pure ([], [Guards.Change at flags (flags .&. complement 4)])) bootPath sysPath bootPath

-- | An image whose start ends in the fault path's test entry (`RootImage.testStart`). The twin is the parent.
stageColdRootTestStart :: FilePath -> FilePath -> FilePath -> IO ()
stageColdRootTestStart prefix bootPath sysPath = do
  flat <- H.readRegular 0x1000000 (prefix ++ ".bin")
  symbols <- H.readRegular 0x1000000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  parent <- H.readRegular 0x2000000 bootPath
  H.ensure (sha flat == RootImage.linkDigest) "the link is not the pinned Root image"
  H.ensure (SwitchOff.hasSwitchOff parent) "the parent lacks the fault path the test start enters"
  stageColdChanges "cold-root-test-start-sd.json" TwinKeepsParent ["link_sha256" .= sha flat]
    (\boot -> (,) [] <$> RootImage.testStart (flat, \name -> F.symbolAddress <$> F.lookupSymbol symbols name) boot) bootPath sysPath bootPath

-- | Replaces the Root link an image holds by the pinned one. The twin is the parent.
stageColdRootUpdate :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdRootUpdate oldPrefix newPrefix bootPath sysPath = do
  old <- rootLink oldPrefix
  new <- rootLink newPrefix
  parent <- H.readRegular 0x2000000 bootPath
  H.ensure (sha (fst new) == RootImage.linkDigest) "the link is not the pinned Root image"
  H.ensure (SwitchOff.hasSwitchOff parent) "the parent lacks the fault path that Root's panics enter"
  constants <- checked (snd new "__root_constants_end")
  shot <- checked (RootImage.shotOf new)
  limits <- if shot == RootImage.NoShot then pure [] else (\table -> ["shot_limits" .= shotLimits table]) <$> checked (RootImage.shotTable new)
  let start = RootImage.imageStart
      loaded = B.take (fromIntegral (constants - start)) (fst new)
  stageColdChanges "cold-root-update-sd.json" TwinKeepsParent
    (limits ++ [ "old_link_sha256" .= sha (fst old), "new_link_sha256" .= sha (fst new)
    , "shot" .= (case shot of RootImage.NoShot -> "none"; RootImage.CameraShot -> "camera"; RootImage.EmulatorShot -> "emulator" :: String)
    , "usb_windows" .= [object ["name" .= name, "start" .= at, "bytes" .= bytes] | (name, at, bytes) <- RootImage.usbWindows]
    , "loaded_range" .= object ["start" .= start, "bytes" .= (constants - start), "sha256" .= sha loaded, "crc32" .= R.crc32 loaded] ])
    (\boot -> (\update stock -> ([], update ++ stock)) <$> RootImage.rootUpdate old new boot <*> RootImage.shotChanges shot boot) bootPath sysPath bootPath

shotLimits :: RootImage.ShotTable -> Value
shotLimits table = object
  [ "deadline_us" .= (10000 * RootImage.tableTicks table), "movement_us" .= RootImage.tableMovement table, "longest_drive_us" .= RootImage.tableDrive table
  , "exposure_us" .= RootImage.tableExposure table, "frame_us" .= RootImage.tableFrame table, "following" .= RootImage.tableFollowing table ]

-- | Prints where the image for the camera and its twin with the emulator's shot differ, and refuses any other difference.
compareShotTwin :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
compareShotTwin bodyPrefix twinPrefix bodyPath twinPath = do
  body <- rootLink bodyPrefix
  twin <- rootLink twinPrefix
  H.ensure (sha (fst body) == RootImage.linkDigest) "the body's link is not the pinned Root image"
  bodyBoot <- H.readRegular 0x2000000 bodyPath
  twinBoot <- H.readRegular 0x2000000 twinPath
  parts <- checked (RootImage.twinDifferences Layout.imageBase body twin bodyBoot twinBoot)
  held <- checked (RootImage.shotTable body)
  sent <- checked (RootImage.shotTable twin)
  L.putStr (encode (object
    [ "body_ffboot_sha256" .= sha bodyBoot, "twin_ffboot_sha256" .= sha twinBoot
    , "differences" .= [object ["part" .= name, "start" .= start, "end" .= end] | (name, start, end) <- parts]
    , "refused_request_bytes" .= RootImage.refusedBytes held sent, "body_limits" .= shotLimits held, "twin_limits" .= shotLimits sent ]) <> "\n")

-- | Prints the words in which start B, the image with the armed test terminal, differs from its image, and refuses a start B
-- that is not that image with `SwitchOff.armedTerminalChanges`.
compareTerminalStart :: FilePath -> FilePath -> IO ()
compareTerminalStart imagePath terminalPath = do
  image <- H.readRegular 0x2000000 imagePath
  terminal <- H.readRegular 0x2000000 terminalPath
  expected <- terminalChanges image >>= applyGuardChanges image
  let words' = [at | at <- [0, 4 .. fromIntegral (B.length image) - 4], atOffset image at 4 /= atOffset terminal at 4]
      others = length [() | (a, b) <- B.zip expected terminal, a /= b]
  H.ensure (B.length image == B.length terminal && others == 0) (show others ++ " bytes of start B are not the image's with the armed terminal")
  L.putStr (encode (object
    [ "ffboot_sha256" .= sha image, "terminal_ffboot_sha256" .= sha terminal
    , "differences" .= [object ["address" .= at, "image" .= U.word32At image (fromIntegral at), "terminal" .= U.word32At terminal (fromIntegral at)] | at <- words'] ]) <> "\n")
  where terminalChanges image = withControlMarker image <$> checked (SwitchOff.armedTerminalChanges image)

rootLink :: FilePath -> IO (B.ByteString, String -> Either String Word32)
rootLink prefix = do
  bytes <- H.readRegular 0x1000000 (prefix ++ ".bin")
  symbols <- H.readRegular 0x1000000 (prefix ++ ".symbols") >>= checked . F.parseSymbols
  pure (bytes, \name -> F.symbolAddress <$> F.lookupSymbol symbols name)

rootControl :: RootImage.Step -> RootImage.Control -> FilePath -> FilePath -> FilePath -> IO ()
rootControl step = stageColdRootImage step RootImage.RestoringExit . Just

-- | An APP1 image that forces one of its rare paths. @symbolsPath@ is the staged loader's.
stageApp1Control :: App1.Control -> FilePath -> FilePath -> FilePath -> IO ()
stageApp1Control control symbolsPath bootPath sysPath = do
  symbols <- H.readRegular 0x400000 symbolsPath
  stageChangesControl "cold-app1-control-sd.json" (App1.controlChanges control symbols) bootPath sysPath

-- | Puts the witness form with the runtime-helper check in an image whose guards refuse NAND and backup writes: the runs of
-- `//replacement/witness:witness-check-runs`, and the check's row at the end of the journal table. The twin is the parent.
stageColdHelperCheck :: FilePath -> FilePath -> FilePath -> IO ()
stageColdHelperCheck bootPath sysPath prefix = do
  runs <- forM [minBound .. maxBound] $ \part ->
    H.readRegular (fromIntegral (Check.runSpace part)) (prefix ++ "-" ++ Check.runName part ++ ".bin")
  let (pageStart, pageBytes) = Check.checkBlock
  stageColdChanges "cold-helper-check-sd.json" TwinKeepsParent ["block" .= object ["start" .= pageStart, "bytes" .= pageBytes]] (\parent -> do
    let word at = U.word32At parent (fromIntegral at)
    (occupied, rows) <- Check.checkRows parent runs
    table <- Table.appendGroup "helper_check" 0xb20800 0xb20a00 journalRowSpace word
    pure (occupied, [Guards.Change (at + fromIntegral offset) (U.word32At old offset) (U.word32At new offset)
        | (at, old, new) <- rows, offset <- [0, 4 .. B.length new - 4]]
      ++ [Guards.Change at (word at) new | (at, new) <- table])) bootPath sysPath bootPath

newtype IdleReport = IdleReport [(Word32, Word32, Word32)]

instance FromJSON IdleReport where
  parseJSON = withObject "idle stage report" $ \o ->
    IdleReport <$> (o .: "patches" >>= mapM (withObject "patch" (\row -> (,,) <$> row .: "address" <*> row .: "old" <*> row .: "new")))

-- | Puts the path that switches armed outputs off in an image with the K-form witness, or, given the idle stage's report, in
-- front of that stage. Nothing arms it. The twin is the parent.
stageColdSwitchOff :: FilePath -> FilePath -> FilePath -> Maybe FilePath -> IO ()
stageColdSwitchOff bootPath sysPath prefix idlePath = do
  runs <- forM [minBound .. maxBound] $ \part ->
    (,) part <$> H.readRegular (fromIntegral (SwitchOff.runSpace part)) (prefix ++ "-" ++ SwitchOff.runName part ++ ".bin")
  idle <- traverse B.readFile idlePath
  report <- traverse (either H.failH pure . eitherDecodeStrict') idle
  let linked part = maybe B.empty id (lookup part runs)
      changes = maybe (SwitchOff.switchOffChanges linked) (\(IdleReport rows) -> SwitchOff.overIdleParkChanges linked rows) report
  stageColdChanges "cold-switch-off-sd.json" TwinKeepsParent
    [ "state" .= [object ["start" .= start, "bytes" .= bytes] | (start, bytes) <- SwitchOff.stateBlocks]
    , "idle_report_sha256" .= fmap sha idle
    , "linked" .= [object ["run" .= SwitchOff.runName part, "start" .= SwitchOff.runStart part, "bytes" .= B.length code, "sha256" .= sha code] | (part, code) <- runs] ]
    changes bootPath sysPath bootPath

-- | The last stage of a camera image: outputs idle before core 0 parks. The twin is the parent.
stageColdIdlePark :: FilePath -> FilePath -> FilePath -> Maybe FilePath -> IO ()
stageColdIdlePark bootPath sysPath linkedPath core1Path = do
  linked <- H.readRegular 0x200 linkedPath
  core1 <- traverse (H.readRegular 0x40) core1Path
  parent <- sha <$> H.readRegular 0x2000000 bootPath
  name <- checked (maybe (Left "the parent is not one of the frozen images this stage takes") Right (lookup parent [(digest, title) | (title, digest) <- IdlePark.parents]))
  stageColdChanges "cold-idle-park-sd.json" TwinKeepsParent
    ["parent" .= name, "linked_sha256" .= sha linked, "linked_bytes" .= B.length linked, "core1_linked_sha256" .= fmap sha core1]
    (IdlePark.idleParkChanges linked core1) bootPath sysPath bootPath

-- | Fails unless the image holds the last stage as the staged image does.
checkIdlePark :: FilePath -> FilePath -> IO ()
checkIdlePark stagedPath imagePath = do
  staged <- H.readRegular 0x2000000 stagedPath
  image <- H.readRegular 0x2000000 imagePath
  changed <- checked (IdlePark.idleParkChanged staged image)
  let row (at, old, new) = "0x" ++ showHex at ": 0x" ++ showHex old " became 0x" ++ showHex new ""
  H.ensure (null changed) ("the idle stage is changed at " ++ show (length changed) ++ " words\n" ++ unlines (map row (take 40 changed)))
  putStrLn ("the idle stage of " ++ sha staged ++ " is intact in " ++ sha image)

-- | Replaces a checked image's witness by a later link, each given by the prefixes of `witness-check-runs` and
-- `witness-spin-runs`.
stageColdWitnessUpdate :: (FilePath, FilePath) -> (FilePath, FilePath) -> FilePath -> FilePath -> FilePath -> IO ()
stageColdWitnessUpdate oldPaths newPaths bootPath sysPath twinPath = do
  let link (check, spin) = (++) <$> forM [minBound .. maxBound] (\part -> H.readRegular (fromIntegral (Check.runSpace part)) (check ++ "-" ++ Check.runName part ++ ".bin"))
        <*> forM Check.spinRuns (\(name, _, space) -> H.readRegular (fromIntegral space) (spin ++ "-" ++ name ++ ".bin"))
      digests runs = [object ["start" .= start, "bytes" .= B.length bytes, "sha256" .= sha bytes] | ((start, _), bytes) <- zip Check.witnessSpaces runs]
  old <- link oldPaths
  new <- link newPaths
  parent <- H.readRegular 0x2000000 bootPath
  hook <- checked (Check.tickHook parent old)
  stageColdChanges "cold-witness-update-sd.json" TwinKeepsParent
    ["old_witness" .= digests old, "new_witness" .= digests new, "core1_tick_hook" .= show hook
    , "interrupt_exit_word" .= Lamp.hex8 (Guards.wordAt parent 0x40360)]
    (\boot -> (,) [] <$> Check.witnessUpdate boot old new) bootPath sysPath twinPath

-- | The frames an image's witness sends besides the status stream, for `replacement/witness/lamp-frames-json.sh`.
printLampFrames :: FilePath -> IO ()
printLampFrames bootPath = do
  boot <- H.readRegular 0x2000000 bootPath
  frames <- checked (Lamp.lampFrames boot)
  L.putStr (encode (object
    [ "ffboot_sha256" .= sha boot, "build_id" .= U.word32At boot (fromIntegral Layout.imageBase + 16)
    , "terminal" .= object ["code" .= Lamp.hex8 (Lamp.terminalCode frames), "pc" .= Lamp.hex8 (Lamp.terminalPc frames), "line" .= Lamp.terminalLine frames, "words" .= Lamp.terminalWords frames]
    , "helper_check" .= Lamp.helperCheck frames, "held_loop_table" .= fmap Lamp.hex8 (Lamp.heldLoops frames) ]))
  putStrLn ""

-- | What `xm1_trace_wire::journal` leaves the table's rows with a 52-record keep-first ring (`ROWS_END - ROWS`).
journalRowSpace :: Word32
journalRowSpace = 672

-- | A guarded image that forces one refusal on every boot.
stageColdNandGuardsControl :: Guards.Control -> FilePath -> FilePath -> IO ()
stageColdNandGuardsControl control = stageChangesControl "cold-nand-guards-control-sd.json" (Guards.controlChanges control)

-- | An image with the helper check and a fault it must report.
stageColdHelperCheckControl :: Check.Control -> FilePath -> FilePath -> IO ()
stageColdHelperCheckControl control = stageChangesControl "cold-helper-check-control-sd.json" (Check.controlChanges control)

withControlMarker :: B.ByteString -> [Guards.Change] -> [Guards.Change]
withControlMarker parent = (++ [controlMarker | Guards.wordAt parent (Guards.changeAddress controlMarker) == 0])

stageChangesControl :: FilePath -> (B.ByteString -> Either String [Guards.Change]) -> FilePath -> FilePath -> IO ()
stageChangesControl reportName changesOf bootPath sysPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha sys == coldSysDigest) "the stage requires the admitted FFSYS"
  changes <- withControlMarker parent <$> checked (changesOf parent)
  boot <- applyGuardChanges parent changes
  writeColdStage bootPath sys boot [(reportName, object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "ffboot_sha256" .= sha boot
    , "build_id" .= U.word32At boot (fromIntegral Layout.imageBase + 16), "patches" .= guardChangeRows changes ])]

-- | The numbering survey (`//replacement/card_reader:survey`) behind stock's scan of the card. Its other words replace traps.
stageCardSurvey :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageCardSurvey elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf linked)
  let entry = 0x719de0
      sections = [(low, (E.sectionAddress s + E.sectionSize s + 3) .&. complement 3) | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0, let low = E.sectionAddress s .&. complement 3]
      bodies = filter ((/= entry) . fst) sections
      new at = fromMaybe 0 (E.wordAt elf at)
      changes = Guards.Change entry 0xe92d4ff0 (new entry) : [Guards.Change at InPlace.bothTrap (new at) | (low, high) <- bodies, at <- [low, low + 4 .. high - 4]]
      changesOf boot = case [at | Guards.Change at old _ <- changes, Guards.wordAt boot at /= old] of
        at : _ -> Left ("the parent holds other code at 0x" ++ showHex at "")
        [] -> Right changes
  H.ensure (length bodies + 1 == length sections) "the survey does not enter at stock's scan"
  stageInPlaceListed (take 1) "cold-card-survey-sd.json"
    ["elf_sha256" .= sha linked, "occupied" .= [object ["start" .= low, "end" .= high] | (low, high) <- bodies]]
    changesOf bootPath sysPath twinPath

-- | Places the photo writer: 17 words of stock's filesystem and its code in Root's old code. The create of
-- `card-create-image` has the same entries, so its image is no parent.
stageCardPictures :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageCardPictures elfPath bootPath sysPath twinPath = do
  let push = 0xe92d48f0
  stageAtEntries "cold-card-pictures-sd.json"
    [ (0x6faa38, push), (0x6ff000, push), (0x6ff138, push), (0x6ffb10, 0xe92d49f0), (0x6ffdcc, 0xe92d49f0), (0x6ffff4, 0xe92d4870)
    , (0x701634, 0xe92d4ff0), (0x7018ec, 0xeb000b00), (0x7018fc, 0xeb001750), (0x701e18, 0xe92d4df0), (0x703f94, 0xe52db004)
    , (0x6ff2b4, push), (0x6ff5ec, 0xe92d4ff0), (0x6ff84c, 0xe92d4ff0), (0x702e30, 0xe92d4ff0), (0x70e1c4, 0xe92d4830), (0x70e328, 0xe92d4830) ]
    elfPath bootPath sysPath twinPath

-- | Places the playback task (`//replacement/playback_task`): stock's call of its dispatcher, and its code where CL1 closed Wi-Fi.
stagePlaybackTask :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stagePlaybackTask = stageAtEntries "cold-playback-task-sd.json" [(0x12154b0, 0xebffd8b0)]

-- | Places our USB (`//replacement/usb_readback`): the word that image 4's abort entries jump through, stock's three questions
-- about the cable and its reset of the controller, and its code in Root's old code.
stageUsbReadback :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageUsbReadback = stageAtEntries "cold-usb-readback-sd.json" usbEntries

-- | Places our USB with the copying of pictures (`//replacement/usb_copy`): the places of `stageUsbReadback`, and the call of
-- the dispatcher in stock's USB task.
stageUsbCopy :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageUsbCopy = stageAtEntries "cold-usb-copy-sd.json" ((0xd8124c, 0xebffff11) : usbEntries)

usbEntries :: [(Word32, Word32)]
usbEntries =
  [ (0x61c8c4, 0x40cac), (0x73ae10, 0xe92d4800), (0x73ae14, 0xe28db004), (0xd7b2bc, 0xe92d4878), (0xd7b98c, 0xe52db004), (0xd7b990, 0xe28db000), (0xec812c, 0xe5133efb) ]

-- | Links over the given words of stock, each with its old value. The other words replace traps.
stageAtEntries :: FilePath -> [(Word32, Word32)] -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageAtEntries reportName entries elfPath bootPath sysPath twinPath = do
  linked <- H.readRegular 0x1000000 elfPath
  elf <- checked (E.parseElf linked)
  let sections = [(low, (E.sectionAddress s + E.sectionSize s + 3) .&. complement 3) | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0, let low = E.sectionAddress s .&. complement 3]
      (atEntries, bodies) = partition ((`elem` map fst entries) . fst) sections
      new at = fromMaybe 0 (E.wordAt elf at)
      changes = [Guards.Change at old (new at) | (at, old) <- entries] ++ [Guards.Change at InPlace.bothTrap (new at) | (low, high) <- bodies, at <- [low, low + 4 .. high - 4]]
      changesOf boot = case [at | Guards.Change at old _ <- changes, Guards.wordAt boot at /= old] of
        at : _ -> Left ("the parent holds other code at 0x" ++ showHex at "")
        [] -> Right changes
  H.ensure (sort [at | (low, high) <- atEntries, at <- [low, low + 4 .. high - 4]] == sort (map fst entries)) ("the link does not enter at stock's " ++ show (length entries) ++ " places")
  stageInPlaceListed (take (length entries)) reportName
    ["elf_sha256" .= sha linked, "occupied" .= [object ["start" .= low, "end" .= high] | (low, high) <- bodies]]
    changesOf bootPath sysPath twinPath

-- | The checked RT1 with a spin of @loops@ turns between the boot clear and the call after it. The spin uses r12 and the
-- flags. Its five words take the start of a fill run in loader A.
stageColdClearDelayControl :: Word32 -> FilePath -> FilePath -> IO ()
stageColdClearDelayControl loops bootPath sysPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha parent == "38541256a0c920b9632b382b458ec318059b477e4cfa6f8c8f7ec945dc0aa2c7" && sha sys == coldSysDigest) "the control requires the checked RT1 and the admitted FFSYS"
  let site = 0x69ce34
      spin = 0x4971c
      next = 0x725a04
      half kind value = kind .|. ((value .&. 0xf000) `shiftL` 4) .|. (value .&. 0xfff)
  oldCall <- checked (branch Call site next)
  newCall <- checked (branch Call site spin)
  back <- checked (branch Jump (spin + 16) next)
  let changes = Guards.Change site oldCall newCall
        : zipWith (\index word -> Guards.Change (spin + 4 * index) 0xe7f000f0 word) [0 ..]
          [half 0xe300c000 (loops .&. 0xffff), half 0xe340c000 (loops `shiftR` 16), 0xe25cc001, 0x1afffffd, back]
  H.ensure (loops > 0 && all (\change -> U.word32At parent (fromIntegral (Guards.changeAddress change)) == Guards.changeOld change) changes) "the control needs a turn count and its preimages"
  boot <- applyGuardChanges parent changes
  writeColdStage bootPath sys boot [("cold-clear-delay-control-sd.json", object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent, "ffboot_sha256" .= sha boot, "loops" .= loops
    , "build_id" .= U.word32At boot (fromIntegral Layout.imageBase + 16), "patches" .= guardChangeRows changes ])]

-- | @report@ with @fields@ added or replaced.
withFields :: Value -> [Pair] -> Value
withFields (Object o) fields = Object (KM.fromList fields <> o)
withFields value _ = value

-- | Writes FFBOOT and FFSYS to the work directory and the reports to the work and result directories. Each of the two
-- also gets `lineage/`: the parent FFBOOT's directory's `*-sd.json` reports other than the stock-role twin's
-- (`stock-role-*`), named by their digest's first 16 hex digits and the report name, and the files of that
-- directory's `lineage/`. The work directory gets `links/` too: the parent's links and this command's, of each of which
-- @boot@ holds at least half.
writeColdStage :: FilePath -> B.ByteString -> B.ByteString -> [(FilePath, Value)] -> IO ()
writeColdStage parentBoot sys boot reports = do
  unread <- checked (Check.checkPanicUnits boot)
  parent <- H.readRegular 0x2000000 parentBoot
  numbers <- checked . KernelNumbers.parseRows =<< readFile "replacement/kernel-numbers.tsv"
  let created = KernelNumbers.creations boot (KernelNumbers.changesBetween parent boot)
      refused = concat [KernelNumbers.refusals numbers name created | (name, _) <- take 1 reports]
  H.ensure (null refused) (unlines refused)
  accepted <- checked . PlaceWords.parseRows =<< readFile "replacement/root_task/place-words.tsv"
  links <- knownLinks parentBoot
  let stray = PlaceWords.refusals accepted (map snd links) parent boot
  H.ensure (null stray) (unlines stray)
  forM_ unread $ \at -> hPutStrLn stderr ("no unit is loaded at the panic at 0x" ++ showHex at "; its callers' units are not checked")
  let withUnread report = case (report, object ["panics_without_a_unit" .= unread]) of
        (Object fields, Object extra) | not (null unread) -> Object (fields <> extra)
        _ -> report
  work <- getEnv "XM1_RUN_WORK"
  result <- getEnv "XM1_RUN_RESULT"
  lineage <- parentLineage (takeDirectory parentBoot)
  B.writeFile (work </> "ffboot.bin") boot
  B.writeFile (work </> "ffsys.bin") sys
  createDirectoryIfMissing False (work </> "links")
  forM_ (M.toList (M.fromList [(sha bytes, bytes) | (bytes, link) <- links, Names.mostlyHeld boot link])) $ \(digest, bytes) -> B.writeFile (work </> "links" </> take 16 digest <.> "elf") bytes
  forM_ [work, result] $ \directory -> do
    mapM_ (\(name, value) -> L.writeFile (directory </> name) (encode (withUnread value) <> "\n")) reports
    createDirectoryIfMissing False (directory </> "lineage")
    mapM_ (\(name, bytes) -> B.writeFile (directory </> "lineage" </> name) bytes) lineage

-- | The ELF files in `links/` beside an FFBOOT, and those among this command's arguments, each a file or a prefix of one.
knownLinks :: FilePath -> IO [(B.ByteString, Names.Link)]
knownLinks bootPath = do
  let beside = takeDirectory bootPath </> "links"
      link path = (\bytes -> (,) bytes . Names.readLink <$> E.parseElf bytes) <$> H.readRegular 0x4000000 path
  present <- doesDirectoryExist beside
  names <- if present then filter ((== ".elf") . takeExtension) . sort <$> listDirectory beside else pure []
  arguments <- getArgs
  given <- filterM doesFileExist (arguments ++ map (<.> "elf") arguments)
  (++) <$> forM names (\name -> link (beside </> name) >>= checked) <*> (rights <$> mapM link given)

parentLineage :: FilePath -> IO [(FilePath, B.ByteString)]
parentLineage directory = do
  let limit = 0x1000000
      carried = directory </> "lineage"
  reports <- filter (\name -> "-sd.json" `isSuffixOf` name && not ("stock-role-" `isPrefixOf` name)) . sort
    <$> listDirectory directory
  own <- forM reports $ \name -> do
    bytes <- H.readRegular limit (directory </> name)
    pure (take 16 (sha bytes) ++ "-" ++ name, bytes)
  hasCarried <- doesDirectoryExist carried
  inherited <- if hasCarried
    then listDirectory carried >>= mapM (\name -> (,) name <$> H.readRegular limit (carried </> name)) . sort
    else pure []
  pure (own ++ inherited)

stageColdPlayback :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdPlayback bootPath sysPath bodyPath elfPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  body <- H.readRegular 0x5000 bodyPath
  elf <- H.readRegular 0x50000 elfPath
  (ColdStage boot report, _) <- composeColdPlayback IndexedCalibration parent sys body elf
  writeColdStage bootPath sys boot [("cold-playback-sd.json", report)]

stageColdFileService :: FS.FileServiceCut -> Maybe FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdFileService cut cardPrefix bootPath sysPath image4Path elfPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  image4 <- H.readRegular 0x300000 image4Path
  elf <- H.readRegular 0x800000 elfPath
  let parentDigest = sha parent
      (accepted, reportName) = case cut of
        FS.WholeFileService ->
          (parentDigest `elem` [calibrationDigest RetainedCalibration, "d9e89e9fe7af674a57b36e79a97d9a7ac4d9b149572950aaf7788f5f87b63c66"],
           "cold-file-service-sd.json")
        FS.WholeFileServiceJournal ->
          (parentDigest `elem` [calibrationDigest RetainedCalibration, calibrationDigest ResidentTransactions],
           "cold-file-service-sd.json")
        FS.WholeFileServiceJournalTail -> (False, "cold-file-service-sd.json")
        FS.JournalTailEntries -> (False, "cold-file-service-sd.json")
        FS.MediaRouteEntry -> (False, "cold-file-service-sd.json")
        FS.ReadWorkersOnly ->
          (parentDigest == "6ec67750368f7f14c92f5e0b92d856bf507bda94d1ee7419514aba5d3be3698c",
           "cold-file-read-workers-sd.json")
        FS.JournalReadProbe ->
          (parentDigest == calibrationDigest RetainedCalibration, "cold-journal-read-probe-sd.json")
        FS.JournalWriteProbe ->
          (parentDigest == calibrationDigest RetainedCalibration, "cold-journal-write-probe-sd.json")
        FS.JournalStartupProbe ->
          (parentDigest `elem` [calibrationDigest RetainedCalibration, "fc675426546cc3e3483d3b2b8e58c5a730e2627010a21bc5f79dae53144e9da8"],
           "cold-journal-startup-probe-sd.json")
        FS.JournalStartupWorkers ->
          (parentDigest == "fc675426546cc3e3483d3b2b8e58c5a730e2627010a21bc5f79dae53144e9da8", "cold-journal-startup-workers-sd.json")
        FS.JournalStartupControl ->
          (parentDigest == "fc675426546cc3e3483d3b2b8e58c5a730e2627010a21bc5f79dae53144e9da8", "cold-journal-startup-control-sd.json")
  H.ensure (accepted && sha sys == coldSysDigest) "cold file service requires the admitted FFBOOT and FFSYS for this cut"
  layout <- traverse (\path -> H.readRegular (128 * 1024 * 1024) path >>= checked . Journal.bindStartupLayout) cardPrefix
  ColdStage boot report <- composeColdFileService cut layout Nothing parent image4 elf
  writeColdStage bootPath sys boot [(reportName, report)]

-- | The images the tail stage accepts: S4 and its stock-role twin, the same on the `media_task_worker_row` control,
-- K4 and its stock-role twin, K5 and its stock-role twin, K6 and its stock-role twin, then K6 with K7a's task journal
-- fields, its twin, K6's lock-leak control and the K3, K4 and K5 controls rebased under that K6.
tailParents :: [String]
tailParents =
  [ "4deed273ced5b21c941fe1221b5e4a8556678ccf806b45a09a9fc7743ea6edf5"
  , "0df97301ebac5043cac0946e3c8094b505e125eb2096caf8063f595a2c5164db"
  , "1e301a9fc19c1b7f66203d717dbfc891d87f60be101140facb707f28cd82343f"
  , "49ac33a27f08eaddcd1cd6246ec97c2ca7788494a45e0a6348349c8b452c0a31"
  , "760261a3ae54cadbe186a097a74e88cec7f486689436412b96aa21456af2939c"
  , "533b8af6cc0f66d2c7b13772674873002a7e6671240c8260339831f8daf81295"
  , "8ea119e143e4c28c9a288e7833b7644c050054d92b356306574280edc580a9ae"
  , "96f5baff488a23037c8a4a7a3d6cb3647cf202f3244bb631af310029d39251a8"
  , "962f606d589e5c3ddbf9ae816b642b3704c2a6c444f3e276b25be20b37107296"
  , "e617c5d883e8441e993833a2aa164c483a5271045eab856e871d5a760a23dda5"
  , "066de63f3b06492e0ffd6e52388a7e58324bb81a2199a2285f335f9cf66cf275"
  , "1270e3e88cb90bc460f00ca792fbd375b7429f805a08a6022a93d45572225d26"
  , "127e055af7f51f51082bbc8528c1c374516524e0f6e28641262fe2b2a488c308"
  , "1dfb043ec4cdf9c646167bcdb83ad9192b0ac0837c58e3a97f8b2ccd7c5f21d5"
  , "30d14271d29e3b2975a04544eed7a7e20cb7cd586c3c6cfa09f74f78460e9e6e"
  , "54228c5e2970bec2bdc46e853ed2a3d6eb17ff38de0a22f53d5a16d2db4045d5"
  , "67f07a6428db7fcb04bc456a5e46b3adf2950b5908b26f18e37ad2739c269632"
  , "697d49392da7c4ec8c844ae4ee0110996022486a2d4e884cf835dd9181e60de2"
  , "70be09c87c8e59eee46ed8d7822f389e83603c04b349b11b84454f0dfec59ed4"
  , "75b01f5a3e04294e773faae58052f7a2402cb974efb218c1fd0279a190fb880b"
  , "88f53795a0bb0aa3f834322963009c32b2ea6a9b6d304535c596fbe114a74d8a"
  , "97ab18d251957e8f6ed2d170389a457dba00b03060f5976bca361b1aab884ab7"
  , "9f71d812cf03aae4ac73d2705b0ffcc6b07319cda458e9bd67410036b5919f45"
  , "c5f9904dca1d3869de8670679182b43e456a55446457b18007f83c72c2706650"
  , "d0e8bee331bef5f10354b32bbd63bbfb7c765ed868050552dd4e29b4c5eb49c2"
  , "e58a9d724f3436f77ac289cafa11d3e3f8a0060bd866f3e2c5e8aa8bff3fb5fa"
  , "f3f6e86be5ac992bab0b3667913f79960a57446da7356ca3c53a58bcab5506af"
  -- KD1's K6 and its full stock twin, then K6 over K5's short-arm control.
  , "63474690754d3d43b83410131db52cdc9195dee81bc7e8238e059bebd61fc8c5"
  , "a5bc4c6cb092fd39fb640d7d800acdc9515396b2342ac7aa817f994914fe4f3a"
  , "efc4969318f74f0bcbfdc382bf16f452ed66fedc4f9daa2105273151e20f2ecc" ]

-- | Publishes the post and media-task entry words of the file service already linked in the parent's bank. The
-- parent's record keeps its body and BSS and takes a new build id; the twin is the same record without the words.
composeColdTail :: B.ByteString -> B.ByteString -> B.ByteString -> IO AppendStage
composeColdTail parent image4 elf = do
  H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16")
    "the tail stage requires canonical stock image 4"
  let header = atOffset parent Layout.imageBase (fromIntegral Layout.headerBytes)
      first = Layout.imageBase + Layout.headerBytes
      priorEnd = Layout.imageBase + U.word32At header 8
      priorBss = R.Bss (U.word32At header 20) (U.word32At header 24)
      priorId = U.word32At header 16
      priorBody = atOffset parent first (fromIntegral (priorEnd - first))
  prior <- checked (R.makeRecord (R.BuildId priorId) (R.BodyBounds first priorEnd) priorBss priorBody)
  H.ensure (prior == atOffset parent Layout.imageBase (B.length prior)) "tail parent record differs from its CRC or bounds"
  whole <- checked (FS.bindColdFileService elf >>= FS.selectFileServiceCut FS.WholeFileServiceJournal)
  tailCut <- checked (FS.bindColdFileService elf >>= FS.selectFileServiceCut FS.JournalTailEntries)
  let rows = [(pc, atOffset parent pc 4, B.take 4 bytes) | FS.Span pc bytes <- FS.coldRetired tailCut]
      build = R.crc32 (U.putWord32 priorId <> B.concat [U.putWord32 pc <> new | (pc,_,new) <- rows])
  H.ensure (holdsFileService parent whole) "the parent bank does not hold this file service link"
  H.ensure (and [atOffset parent pc 4 == bytes | FS.Span pc bytes <- FS.coldRetired whole])
    "the parent does not publish the journal cut's entries"
  H.ensure (length rows == 2 && all (\(pc, old, new) -> old == atOffset image4 (pc - 0x61c400) 4 && old /= new) rows && build /= priorId)
    "tail entries are not unpublished stock words of the parent"
  record <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first priorEnd) priorBss priorBody)
  let recordChange = (Layout.imageBase, atOffset parent Layout.imageBase (B.length record), record)
  owned <- composeChanges parent (recordChange : rows)
  twin <- composeChanges parent [recordChange]
  ownedCalls <- checked (Charger.prove owned)
  _ <- checked (Charger.prove twin)
  let changed = (Layout.imageBase, Layout.imageBase + Layout.headerBytes) : [(pc, pc + 4) | (pc,_,_) <- rows]
      span' (a, b) = object ["start" .= a, "end" .= b, "parent_sha256" .= sha (atOffset parent a (fromIntegral (b-a))),
        "owned_sha256" .= sha (atOffset owned a (fromIntegral (b-a)))]
  pure (AppendStage owned twin (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= sha parent
    , "ffboot_sha256" .= sha owned, "stock_role_ffboot_sha256" .= sha twin, "ffsys_sha256" .= coldSysDigest
    , "build_id" .= build, "parent_build_id" .= priorId, "elf_sha256" .= sha elf, "charger_callers" .= ownedCalls
    , "entries" .= [object ["name" .= FS.entryName entry, "site" .= FS.entrySite entry, "target" .= FS.entryTarget entry]
        | entry <- FS.coldEntries tailCut]
    , "publications" .= [object ["address" .= pc, "old" .= U.word32At old 0, "new" .= U.word32At new 0] | (pc,old,new) <- rows]
    , "changed_spans" .= map span' changed ]))

-- | Whether @parent@'s bank holds @whole@'s linked body, the card layout words the journal stage binds aside.
holdsFileService :: B.ByteString -> FS.ColdFileService -> Bool
holdsFileService = JournalPlace.holdsService

stageColdTail :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdTail bootPath sysPath image4Path elfPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  image4 <- H.readRegular 0x300000 image4Path
  elf <- H.readRegular 0x800000 elfPath
  H.ensure (sha parent `elem` tailParents && sha sys == coldSysDigest) "the tail stage requires an admitted parent FFBOOT and FFSYS"
  AppendStage owned twin report <- composeColdTail parent image4 elf
  work <- getEnv "XM1_RUN_WORK"
  B.writeFile (work </> "stock-role-ffboot.bin") twin
  writeColdStage bootPath sys owned [("cold-tail-sd.json", report)]

stageColdMedia :: Maybe FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageColdMedia cardPrefix bootPath sysPath image4Path jpegBodyPath jpegElfPath serviceElfPath = do
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  image4 <- H.readRegular 0x300000 image4Path
  jpegBody <- H.readRegular 0x5000 jpegBodyPath
  jpegElf <- H.readRegular 0x50000 jpegElfPath
  serviceElf <- H.readRegular 0x800000 serviceElfPath
  profile <- coldMediaParent parent
  (ColdStage withPlayback playbackReport, receipt) <- composeColdPlayback profile parent sys jpegBody jpegElf
  layout <- traverse (\path -> H.readRegular (128 * 1024 * 1024) path >>= checked . Journal.bindStartupLayout) cardPrefix
  let cut = maybe FS.WholeFileService (const FS.WholeFileServiceJournal) cardPrefix
  ColdStage boot serviceReport <- composeColdFileService cut layout receipt withPlayback image4 serviceElf
  writeColdStage bootPath sys boot [("cold-playback-sd.json", playbackReport), ("cold-file-service-sd.json", serviceReport)]

main :: IO ()
main = getArgs >>= \args -> case args of
  ["cold-media", parentBoot, parentSys, image4, jpegBody, jpegElf, serviceElf] ->
    stageColdMedia Nothing parentBoot parentSys image4 jpegBody jpegElf serviceElf
  ["cold-media", parentBoot, parentSys, image4, jpegBody, jpegElf, serviceElf, cardPrefix] ->
    stageColdMedia (Just cardPrefix) parentBoot parentSys image4 jpegBody jpegElf serviceElf
  ["cold-file-service", parentBoot, parentSys, image4, elf] -> stageColdFileService FS.WholeFileService Nothing parentBoot parentSys image4 elf
  ["cold-file-read-workers", parentBoot, parentSys, image4, elf] -> stageColdFileService FS.ReadWorkersOnly Nothing parentBoot parentSys image4 elf
  ["cold-journal-read-probe", parentBoot, parentSys, image4, elf] -> stageColdFileService FS.JournalReadProbe Nothing parentBoot parentSys image4 elf
  ["cold-journal-write-probe", parentBoot, parentSys, image4, elf] -> stageColdFileService FS.JournalWriteProbe Nothing parentBoot parentSys image4 elf
  ["cold-journal-startup-probe", parentBoot, parentSys, image4, elf, cardPrefix] ->
    stageColdFileService FS.JournalStartupProbe (Just cardPrefix) parentBoot parentSys image4 elf
  ["cold-journal-startup-workers", parentBoot, parentSys, image4, elf, cardPrefix] ->
    stageColdFileService FS.JournalStartupWorkers (Just cardPrefix) parentBoot parentSys image4 elf
  ["cold-journal-startup-control", parentBoot, parentSys, image4, elf, cardPrefix] ->
    stageColdFileService FS.JournalStartupControl (Just cardPrefix) parentBoot parentSys image4 elf
  ["cold-playback", parentBoot, parentSys, body, elf] -> stageColdPlayback parentBoot parentSys body elf
  ["cold-tail", parentBoot, parentSys, image4, elf] -> stageColdTail parentBoot parentSys image4 elf
  ["cold-display", parentBoot, parentSys, image4, body, symbols] -> do
    canonical <- H.readRegular 0x300000 image4
    stageAppend "cold-display-sd.json" displayParents 0x4300 (\parent -> composeColdDisplay parent canonical) parentBoot parentSys body symbols
  ["cold-guard", parentBoot, parentSys, body, symbols] ->
    stageAppend "cold-guard-sd.json" guardParents 0x2000 composeColdGuard parentBoot parentSys body symbols
  ["cold-render", parentBoot, parentSys, body, symbols] ->
    stageAppend "cold-render-sd.json" renderParents 0x40000 composeColdRender parentBoot parentSys body symbols
  ["cold-timer", parentBoot, parentSys, image4, timerA, timerB, guard, guardSymbols] ->
    stageColdTimer parentBoot parentSys image4 timerA timerB guard guardSymbols
  ["cold-queues", parentBoot, parentSys, prefix] -> stageColdQueues parentBoot parentSys prefix
  ["cold-semaphores", parentBoot, parentSys, prefix] -> stageColdSemaphores parentBoot parentSys prefix
  ["cold-flags", parentBoot, parentSys, prefix] -> stageColdFlags parentBoot parentSys prefix
  ["cold-helpers", parentBoot, parentSys, prefix] -> stageColdHelpers parentBoot parentSys prefix
  ["cold-helper-rows", parentBoot, parentSys, plainPrefix, prefix] -> stageHelperRows parentBoot parentSys plainPrefix prefix Nothing
  ["cold-helper-rows", parentBoot, parentSys, plainPrefix, prefix, twin] ->
    stageHelperRows parentBoot parentSys plainPrefix prefix (Just twin)
  ["cold-own-first", parentBoot, parentSys, prefix] -> stageColdOwnFirst parentBoot parentSys prefix
  ["cold-tasks", parentBoot, parentSys, prefix] -> stageColdTasks parentBoot parentSys prefix
  "cold-lifecycle" : parentBoot : parentSys : prefix : refreshes -> stageColdLifecycle parentBoot parentSys prefix refreshes
  ["cold-records", parentBoot, parentSys, prefix] -> stageBankUnit recordUnit inKd2 parentBoot parentSys prefix
  ["cold-witness", parentBoot, parentSys, prefix] -> stageColdWitness parentBoot parentSys prefix
  ["cold-cyclic", parentBoot, parentSys, prefix] -> stageBankUnit cyclicUnit (\_ parent -> pure (sha parent `elem` cyclicParents)) parentBoot parentSys prefix
  ["cold-scheduler", parentBoot, parentSys, prefix] -> stageBankUnit schedulerUnit inKd2 parentBoot parentSys prefix
  ["cold-dispatch", parentBoot, parentSys, prefix] -> stageBankUnit dispatchUnit inKd2 parentBoot parentSys prefix
  ["cold-witness-control", control, parentBoot, parentSys] -> stageWitnessControl control parentBoot parentSys
  "cold-journal-table" : parentBoot : parentSys : elf : manifests@(_ : _) ->
    stageColdJournalTable TableOnly parentBoot parentSys elf manifests
  "cold-journal-table-exception-words" : parentBoot : parentSys : elf : manifests@(_ : _) ->
    stageColdJournalTable WithExceptionWords parentBoot parentSys elf manifests
  "cold-journal-table-exception-words-control" : parentBoot : parentSys : elf : manifests@(_ : _) ->
    stageColdJournalTable ExceptionWordsControl parentBoot parentSys elf manifests
  "cold-journal-table-outside-control" : parentBoot : parentSys : elf : manifests@(_ : _) ->
    stageColdJournalTable OutsideRowControl parentBoot parentSys elf manifests
  "cold-journal-table-over-budget-control" : parentBoot : parentSys : elf : manifests@(_ : _) ->
    stageColdJournalTable OverBudgetControl parentBoot parentSys elf manifests
  ["cold-core1-regions", parentBoot, parentSys, prefix] -> stageColdCore1Regions parentBoot parentSys prefix Nothing
  ["cold-core1-regions", parentBoot, parentSys, prefix, twin] -> stageColdCore1Regions parentBoot parentSys prefix (Just twin)
  ["cold-runtime-helpers-update", old4, new4, oldA, newA, oldB, newB, parentBoot, parentSys, twin] ->
    stageColdHelpersUpdate [(Helpers.Image4, old4, new4), (Helpers.LoaderA, oldA, newA), (Helpers.LoaderB, oldB, newB)] parentBoot parentSys twin
  "cold-runtime-helpers" : helpers : parentBoot : parentSys : image4 : contract4 : prefix4 : loaderA : contractA : prefixA : loaderB : contractB : prefixB : twin
    | length twin <= 1, Just selection <- lookup helpers [("all", Helpers.EveryHelper), ("without-early", Helpers.WithoutEarlyHelpers)] ->
      stageColdRuntimeHelpers selection parentBoot parentSys
        [ (Helpers.Image4, HelperFiles image4 contract4 prefix4), (Helpers.LoaderA, HelperFiles loaderA contractA prefixA)
        , (Helpers.LoaderB, HelperFiles loaderB contractB prefixB) ] (listToMaybe twin)
  ["cold-clear-delay-control", loops, parentBoot, parentSys] | [(turns, "")] <- reads loops -> stageColdClearDelayControl turns parentBoot parentSys
  ["cold-log-closed", parentBoot, parentSys, twin] -> stageColdLogClosed parentBoot parentSys twin
  ["cold-vectors", vectorsA, vectorsB, wait, oldElf, newElf, parentBoot, parentSys] -> stageColdVectors vectorsA vectorsB wait oldElf newElf parentBoot parentSys
  ["cold-vectors-control", name, parentBoot, parentSys] | Just control <- lookup name Vectors.controls ->
    stageChangesControl "cold-vectors-control-sd.json" (Vectors.controlChange control) parentBoot parentSys
  "cold-journal-area" : oldElf : newElf : parentBoot : parentSys : twin : groups -> stageColdJournalArea groups oldElf newElf parentBoot parentSys twin
  ["cold-service-update", oldElf, newElf, parentBoot, parentSys, twin] -> stageColdServiceUpdate oldElf newElf parentBoot parentSys twin
  ["cold-waits", prefix, tables, parentBoot, parentSys] -> stageColdWaits prefix tables parentBoot parentSys
  ["cold-core1-step", prefix, parentBoot, parentSys, twin] -> stageColdCore1Step prefix parentBoot parentSys twin
  ["cold-held-loops", parentBoot, parentSys, twin] -> stageColdHeldLoops parentBoot parentSys twin
  ["cold-media-route", image4, elf, parentBoot, parentSys, twin] -> stageColdMediaRoute image4 elf parentBoot parentSys twin
  ["cold-numbering", image4, elf, symbols, parentBoot, parentSys, twin] -> stageColdNumbering image4 elf symbols parentBoot parentSys twin
  ["cold-time-services", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldTimeServices image4 elf root parentBoot parentSys twin
  ["cold-time-services-update", image4, old, new, parentBoot, parentSys, twin] ->
    stageColdUnitUpdate "cold-time-services-update-sd.json" InPlace.timeServices image4 old new parentBoot parentSys twin
  ["cold-task-creation", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldTaskCreation image4 elf root parentBoot parentSys twin
  ["cold-kernel-wrappers", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldKernelWrappers image4 elf root parentBoot parentSys twin
  ["cold-start-up", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldStartUp image4 elf root parentBoot parentSys twin
  ["cold-flicker-detector", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldFlickerDetector image5 elf root parentBoot parentSys twin
  ["cold-capture-floor", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldCaptureFloor image5 elf root parentBoot parentSys twin
  ["cold-exposure-evaluation", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldExposureEvaluation image5 elf root parentBoot parentSys twin
  ["cold-exposure-light", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldExposureLight image5 elf root parentBoot parentSys twin
  ["cold-white-balance", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldWhiteBalance image5 elf root parentBoot parentSys twin
  ["cold-exposure-correction", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldExposureCorrection image5 elf root parentBoot parentSys twin
  ["cold-shot-balance", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldShotBalance image5 elf root parentBoot parentSys twin
  ["cold-shot-targets", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldShotTargets image5 elf root parentBoot parentSys twin
  ["cold-frame-measurement", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldFrameMeasurement image5 elf root parentBoot parentSys twin
  ["cold-live-view", image5, elf, parentBoot, parentSys, twin] -> stageColdLiveView image5 elf parentBoot parentSys twin
  ["cold-frame-evaluation", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldFrameEvaluation image5 elf root parentBoot parentSys twin
  ["cold-frame-balance", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldFrameBalance image5 elf root parentBoot parentSys twin
  ["cold-loader-services-a", loader, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldLoaderServicesA loader elf root parentBoot parentSys twin
  ["cold-loader-services-b", loader, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldLoaderServicesB loader elf root parentBoot parentSys twin
  ["cold-loader-start", loader, failure, oldVectors, newVectors, oldService, newService, elf, root, parentBoot, parentSys, twin] ->
    stageColdLoaderStart loader failure (oldVectors, newVectors) (oldService, newService) elf root parentBoot parentSys twin
  ["cold-peer-start", loader, oldA, oldB, newA, newB, elf, root, parentBoot, parentSys, twin] ->
    stageColdPeerStart loader (oldA, oldB) (newA, newB) elf root parentBoot parentSys twin
  ["cold-serial-port", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldSerialPort image4 elf root parentBoot parentSys twin
  ["cold-input", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldInput image4 elf root parentBoot parentSys twin
  ["cold-clocks", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldClocks image4 elf root parentBoot parentSys twin
  ["cold-adc", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldAdc image4 elf root parentBoot parentSys twin
  ["cold-clock-chip", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldClockChip image4 elf root parentBoot parentSys twin
  ["cold-clock-chip-sets-date", image4, old, new, parentBoot, parentSys, twin] ->
    stageColdUnitUpdate "cold-clock-chip-sets-date-sd.json" InPlace.clockChip image4 old new parentBoot parentSys twin
  ["cold-lamps", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldLamps image4 elf root parentBoot parentSys twin
  ["cold-television", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldTelevision image4 elf root parentBoot parentSys twin
  ["cold-calendar", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldCalendar image4 elf root parentBoot parentSys twin
  ["cold-key-sounds", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldKeySounds image4 elf root parentBoot parentSys twin
  ["cold-silent-sound", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldSilentSound image4 elf root parentBoot parentSys twin
  ["cold-face-search", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldFaceSearch image4 elf root parentBoot parentSys twin
  ["cold-lamps-control", name, parentBoot, parentSys] | Just control <- lookup name InPlace.lampControls ->
    stageChangesControl "cold-lamps-control-sd.json" (InPlace.lampControl control) parentBoot parentSys
  ["cold-panel-task", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldPanelTask image4 elf root parentBoot parentSys twin
  ["cold-image-input", image4, image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnitInBoth coldImageInput image4 image5 elf root parentBoot parentSys twin
  ["cold-image-parameters", image4, image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnitInBoth coldImageParameters image4 image5 elf root parentBoot parentSys twin
  ["cold-image-page-11", image4, image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnitInBoth coldImagePage11 image4 image5 elf root parentBoot parentSys twin
  ["cold-image-sensor-supply", image4, image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnitInBoth coldImageSensorSupply image4 image5 elf root parentBoot parentSys twin
  ["cold-window-converter", image4, image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnitInBoth coldWindowConverter image4 image5 elf root parentBoot parentSys twin
  ["cold-development-drivers", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldDevelopmentDrivers image4 elf root parentBoot parentSys twin
  ["cold-timer-channels", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldTimerChannels image4 elf root parentBoot parentSys twin
  ["cold-image-statistics", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldImageStatistics image4 elf root parentBoot parentSys twin
  ["cold-image-levels", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldImageLevels image4 elf root parentBoot parentSys twin
  ["cold-image-outputs", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldImageOutputs image4 elf root parentBoot parentSys twin
  ["cold-image-sensor-clocks", image5, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldImageSensorClocks image5 elf root parentBoot parentSys twin
  ["cold-output-task", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldOutputTask image4 elf root parentBoot parentSys twin
  ["cold-loaded-areas", image4, elf, root, parentBoot, parentSys, twin] ->
    stageColdUnit coldLoadedAreas image4 elf root parentBoot parentSys twin
  ["cold-task-creation-control", name, parentBoot, parentSys] | Just control <- lookup name InPlace.creationControls ->
    stageChangesControl "cold-task-creation-control-sd.json" (InPlace.creationControl control) parentBoot parentSys
  ["cold-machines", image4, plain, unit, elf, parentBoot, parentSys, twin] -> stageColdMachines image4 plain unit elf parentBoot parentSys twin
  ["cold-app1-control", name, symbols, parentBoot, parentSys] | Just control <- App1.parseControl name -> stageApp1Control control symbols parentBoot parentSys
  ["cold-ui-interface", elf, parentBoot, parentSys, twin] -> stageColdUiInterface elf parentBoot parentSys twin
  ["cold-ui-interface-camera", parentDigest, elf, parentBoot, parentSys, twin] -> stageColdUiInterfaceCamera parentDigest elf parentBoot parentSys twin
  "cold-ui-interface-traps" : dat : analysis : pieces : elf : parentBoot : parentSys : twin : links -> stageColdUiInterfaceTraps dat analysis pieces elf parentBoot parentSys twin links
  "cold-root-traps" : dat : analysis : pieces : parentBoot : parentSys : twin : links -> stageColdRootTraps dat analysis pieces parentBoot parentSys twin links
  "cold-closed-requests" : dat : analysis : pieces : elf : parentBoot : parentSys : twin : links -> stageColdClosedRequests dat analysis pieces elf parentBoot parentSys twin links
  ["cold-settings", ui, elf, parentBoot, parentSys, twin] -> stageColdSettings (if ui == "-" then Nothing else Just ui) elf parentBoot parentSys twin
  ["cold-photo-file", image4, image5, plain, before, numbering, machine, exif, name, facade, parentBoot, parentSys, twin] ->
    stageColdPhotoFile image4 image5 plain [before, numbering, machine, exif, name, facade] parentBoot parentSys twin
  ["cold-development", image4, image5, plain, facade, elf, entries, parentBoot, parentSys, twin] ->
    stageColdDevelopment image4 image5 plain facade elf entries parentBoot parentSys twin
  ["picture-watch", image5, elf, parentBoot, parentSys, twin] -> stagePictureWatch False image5 elf parentBoot parentSys twin
  ["picture-watch-control", image5, elf, parentBoot, parentSys, twin] -> stagePictureWatch True image5 elf parentBoot parentSys twin
  ["cold-ui-measure", elf, parentBoot, parentSys, twin] -> stageColdUiMeasure UiUnits.StripClear elf parentBoot parentSys twin
  ["cold-ui-measure-control", elf, parentBoot, parentSys, twin] -> stageColdUiMeasure UiUnits.StripInUse elf parentBoot parentSys twin
  "cold-property" : dat : analysis : prefix : parentBoot : parentSys : twin : link | length link <= 1 -> stageColdProperty dat analysis prefix link parentBoot parentSys twin
  "cold-record-store" : dat : analysis : prefix : parentBoot : parentSys : twin : link | length link <= 1 -> stageColdRecords dat analysis prefix link parentBoot parentSys twin
  ["cold-render-update", dat, analysis, old, new, parentBoot, parentSys, twin] -> stageColdRenderUpdate dat analysis old new parentBoot parentSys twin
  ["cold-card-read", dat, analysis, elf, parentBoot, parentSys, twin] -> stageColdCardRead dat analysis elf parentBoot parentSys twin
  ["cold-card-write", dat, analysis, readElf, elf, parentBoot, parentSys, twin] -> stageColdCardWrite dat analysis readElf elf parentBoot parentSys twin
  -- Clears the lamp page's `LATCH` flag: status frames go on after the start-up gate.
  ["cold-card-read-control", "status-frames", parentBoot, parentSys] -> stageChangesControl "cold-card-read-control-sd.json"
    (\boot -> let flags = 0xb2060c in if Guards.wordAt boot flags == 0xf then Right [Guards.Change flags 0xf 0xe] else Left "the witness flags are not the ones the control expects")
    parentBoot parentSys
  ["cold-card-pictures", elfPath, parentBoot, parentSys, twinBoot] -> stageCardPictures elfPath parentBoot parentSys twinBoot
  ["cold-usb-readback", elfPath, parentBoot, parentSys, twinBoot] -> stageUsbReadback elfPath parentBoot parentSys twinBoot
  ["cold-usb-copy", elfPath, parentBoot, parentSys, twinBoot] -> stageUsbCopy elfPath parentBoot parentSys twinBoot
  ["cold-playback-task", elfPath, parentBoot, parentSys, twinBoot] -> stagePlaybackTask elfPath parentBoot parentSys twinBoot
  ["cold-card-survey", elfPath, parentBoot, parentSys, twinBoot] -> stageCardSurvey elfPath parentBoot parentSys twinBoot
  ["card-reader-trial", elfPath, parentBoot, parentSys] -> do
    elf <- H.readRegular 0x1000000 elfPath >>= checked . E.parseElf
    let words' = [ at | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0
                 , at <- [E.sectionAddress s .&. complement 3, (E.sectionAddress s .&. complement 3) + 4 .. E.sectionAddress s + E.sectionSize s - 1] ]
    stageChangesControl "card-reader-trial-control-sd.json"
      (\boot -> Right [change | at <- words', Just new <- [E.wordAt elf at], let change = Guards.Change at (Guards.wordAt boot at) new, Guards.changeOld change /= new])
      parentBoot parentSys
  ["all-stock", image4, plain, unit, twin] -> writeAllStock image4 plain unit twin
  ["cold-loader", parentBoot, parentSys, prefix] -> stageColdLoader parentBoot parentSys prefix
  ["cold-root-soak-control", parentBoot, parentSys, prefix] -> stageRootSoak RootImage.AsLinked parentBoot parentSys prefix
  ["cold-root-soak-control", "past-a-tick", parentBoot, parentSys, prefix] -> stageRootSoak RootImage.PastATick parentBoot parentSys prefix
  ["cold-root-image", "soak", parentBoot, parentSys, prefix] -> stageColdRootImage RootImage.Soak RootImage.RestoringExit Nothing parentBoot parentSys prefix
  ["cold-root-image", "soak-stock-exit-control", parentBoot, parentSys, prefix] -> stageColdRootImage RootImage.Soak RootImage.StockExit Nothing parentBoot parentSys prefix
  ["cold-root-image", "soak-task-panic", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.TaskPanic parentBoot parentSys prefix
  ["cold-root-image", "owned-root-panic", parentBoot, parentSys, prefix] -> rootControl RootImage.Owned RootImage.RootPanic parentBoot parentSys prefix
  ["cold-root-image", "soak-guard-damage", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.GuardDamage parentBoot parentSys prefix
  ["cold-root-image", "owned-guard-damage", parentBoot, parentSys, prefix] -> rootControl RootImage.Owned RootImage.GuardDamage parentBoot parentSys prefix
  ["cold-root-image", "soak-masked-panic", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.MaskedPanic parentBoot parentSys prefix
  ["cold-root-image", "soak-handler-panic", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.HandlerPanic parentBoot parentSys prefix
  ["cold-root-image", "soak-thumb-abort", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.ThumbAbort parentBoot parentSys prefix
  ["cold-root-image", "soak-thumb-svc", parentBoot, parentSys, prefix] -> rootControl RootImage.Soak RootImage.ThumbService parentBoot parentSys prefix
  ["cold-root-image", "owned", parentBoot, parentSys, prefix] -> stageColdRootImage RootImage.Owned RootImage.RestoringExit Nothing parentBoot parentSys prefix
  ["cold-root-image", "owned-alone", parentBoot, parentSys, prefix] -> stageColdRootImage RootImage.OwnedAlone RootImage.RestoringExit Nothing parentBoot parentSys prefix
  "cold-domain-b" : "kd3a" : loader : parentBoot : parentSys : links -> stageColdDomainB DomainB.Families loader parentBoot parentSys links
  "cold-domain-b" : "kd3b" : loader : parentBoot : parentSys : links -> stageColdDomainB DomainB.Scheduler loader parentBoot parentSys links
  ["cold-primary-interrupts", loader, parentBoot, parentSys, linkPath] -> stageColdPrimaryInterrupts loader parentBoot parentSys linkPath
  "cold-domain-b" : "kd4a" : loader : parentBoot : parentSys : links -> stageColdDomainB DomainB.Interrupts loader parentBoot parentSys links
  ["cold-helper-check", parentBoot, parentSys, prefix] -> stageColdHelperCheck parentBoot parentSys prefix
  ["lamp-frames", boot] -> printLampFrames boot
  ["cold-switch-off-control", parentBoot, parentSys] -> stageChangesControl "cold-switch-off-control-sd.json" (SwitchOff.armedFaultChanges SwitchOff.Shutter) parentBoot parentSys
  ["cold-switch-off-control", "reset", parentBoot, parentSys] -> stageChangesControl "cold-switch-off-control-sd.json" (SwitchOff.armedFaultChanges SwitchOff.MotorReset) parentBoot parentSys
  ["cold-idle-park-control", "motor-held-lock-reset", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.MotorHeldLockReset) parentBoot parentSys
  ["cold-full-stack-control", "armed", boot, sys] -> stageChangesControl "cold-full-stack-control-sd.json" (SwitchOff.fullStackFaultChanges SwitchOff.Armed) boot sys
  ["cold-full-stack-control", "unarmed", boot, sys] -> stageChangesControl "cold-full-stack-control-sd.json" (SwitchOff.fullStackFaultChanges SwitchOff.Unarmed) boot sys
  ["cold-switch-off-terminal", parentBoot, parentSys] -> stageChangesControl "cold-switch-off-terminal-sd.json" SwitchOff.armedTerminalChanges parentBoot parentSys
  ["cold-switch-off", parentBoot, parentSys, prefix] -> stageColdSwitchOff parentBoot parentSys prefix Nothing
  ["cold-switch-off", parentBoot, parentSys, prefix, idle] -> stageColdSwitchOff parentBoot parentSys prefix (Just idle)
  ["cold-idle-park", parentBoot, parentSys, stores] -> stageColdIdlePark parentBoot parentSys stores Nothing
  ["cold-idle-park", parentBoot, parentSys, stores, core1] -> stageColdIdlePark parentBoot parentSys stores (Just core1)
  ["idle-park-check", stagedBoot, boot] -> checkIdlePark stagedBoot boot
  ["cold-idle-park-control", "motor-held-domain-b", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.MotorHeldDomainB) parentBoot parentSys
  ["cold-idle-park-control", "motor-fault", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.MotorFault) parentBoot parentSys
  ["cold-idle-park-control", "drive-fault", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.DriveFault) parentBoot parentSys
  ["cold-idle-park-control", "first-store-fault", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.FirstStoreFault) parentBoot parentSys
  ["cold-idle-park-control", "last-store-fault", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.LastStoreFault) parentBoot parentSys
  ["cold-idle-park-control", "motor-held-lock-armed", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.MotorHeldLockArmed) parentBoot parentSys
  ["cold-idle-park-control", "motor-held-lock", parentBoot, parentSys] -> stageChangesControl "cold-idle-park-control-sd.json" (IdlePark.controlChanges IdlePark.MotorHeldLock) parentBoot parentSys
  ["compare-shot-twin", bodyPrefix, twinPrefix, bodyBoot, twinBoot] -> compareShotTwin bodyPrefix twinPrefix bodyBoot twinBoot
  ["cold-root-update", oldPrefix, newPrefix, parentBoot, parentSys] -> stageColdRootUpdate oldPrefix newPrefix parentBoot parentSys
  ["compare-terminal-start", boot, terminalBoot] -> compareTerminalStart boot terminalBoot
  ["cold-terminal-off", parentBoot, parentSys] -> stageColdTerminalOff parentBoot parentSys
  ["cold-root-test-start", prefix, parentBoot, parentSys] -> stageColdRootTestStart prefix parentBoot parentSys
  ["cold-witness-update", oldPrefix, oldBank, newPrefix, newBank, parentBoot, parentSys, twin] ->
    stageColdWitnessUpdate (oldPrefix, oldBank) (newPrefix, newBank) parentBoot parentSys twin
  ["cold-helper-check-control", "loader-a-compare", mutants, parentBoot, parentSys] -> do
    mutantRun <- H.readRegular 4096 mutants
    stageColdHelperCheckControl (Check.LoaderACompare mutantRun) parentBoot parentSys
  ["cold-helper-check-control", "probe-without-it", parentBoot, parentSys] -> stageColdHelperCheckControl Check.ProbeWithoutIt parentBoot parentSys
  ["cold-helper-check-control", "probe-svc", parentBoot, parentSys] -> stageColdHelperCheckControl Check.ProbeSvc parentBoot parentSys
  ["cold-helper-check-control", "tick-start-panic", parentBoot, parentSys] -> stageColdHelperCheckControl Check.TickStartPanic parentBoot parentSys
  ["cold-helper-check-control", "core1-thumb-ticks", parentBoot, parentSys] -> stageColdHelperCheckControl Check.Core1ThumbTicks parentBoot parentSys
  ["cold-helper-check-control", "first-helper-svc", parentBoot, parentSys] -> stageColdHelperCheckControl Check.FirstHelperSvc parentBoot parentSys
  ["cold-power-off-delay", parentBoot, parentSys] ->
    stageColdChanges "cold-power-off-delay-sd.json" TwinKeepsParent [] PowerOffDelay.powerOffDelayChanges parentBoot parentSys parentBoot
  ["cold-nand-guards", rows, parentBoot, parentSys, twin] | Just set <- Guards.parseRowSet rows -> stageColdNandGuards set parentBoot parentSys twin
  ["cold-nand-guards-control", name, parentBoot, parentSys] | Just control <- Guards.parseControl name -> stageColdNandGuardsControl control parentBoot parentSys
  ["root-startup-resident", image5, image5Symbols, plain, plainSymbols, parentBoot, parentSys, dat, image4] -> do
    image5Artifact <- linked 388 image5 image5Symbols
    plainArtifact <- linked 244 plain plainSymbols
    stageResidentLoaders image5Artifact plainArtifact parentBoot parentSys dat image4
  ["root-startup-task60", body, symbols, parentBoot, parentSys, dat, image4] -> do
    actor <- linked 0x20000 body symbols
    stageResidentTask60 actor parentBoot parentSys dat image4
  "guarded-registration" : appBin : appSymbols : rest -> stageOwned RefuseCharger appBin appSymbols rest
  "owned-registration" : appBin : appSymbols : rest -> stageOwned StockCharger appBin appSymbols rest
  "registration" : rest -> stageWith (Registration Retained) rest
  "root-owned-registration" : rest -> stageWith (Registration OwnedAtRoot) rest
  "root-milestones" : rest -> stageWith (RootMilestones StockApplication) rest
  "root-task1" : rest -> stageTask1 StockInitializers rest
  "root-startup" : rest -> stageStartup WithoutReceipt rest
  "root-startup-receipt" : rest -> stageStartup (WithReceipt StockHeap) rest
  "root-startup-heap" : bin : symbols : rest -> do
    heap <- OwnedFixedHeap <$> linked (App.imageLimit App.GeneralHeap) bin symbols
    stageStartup (WithReceipt heap) rest
  rest -> stageWith RootTrace rest
  where
    linked size image symbols =
      App.LinkedImage <$> (App.ImageBytes <$> H.readRegular size image) <*> (App.SymbolBytes <$> H.readRegular 0x10000 symbols)
    stageStartup telemetry (init5 : init5Symbols : constructors : constructorSymbols : rest) = do
      initializers <- OwnedInitializers telemetry <$> linked 0x10000 init5 init5Symbols <*> linked 0x10000 constructors constructorSymbols
      stageTask1 initializers rest
    stageStartup _ _ = H.failH "startup staging requires INIT5 INIT5_SYMBOLS CONSTRUCTORS CONSTRUCTOR_SYMBOLS"
    stageTask1 initializers (actor : actorSymbols : pump : pumpSymbols : rest) = do
      application <- OwnedTask1 <$> linked 0x30000 actor actorSymbols <*> linked 0x10000 pump pumpSymbols <*> pure initializers
      stageWith (RootMilestones application) rest
    stageTask1 _ _ = H.failH "application staging requires ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS"
    stageOwned policy bin symbols rest = do
      app <- admitApp bin symbols
      stageWith (Registration (Owned policy app)) rest
    stageWith kind [encoder, rebuild, decoder, builder, body, symbols, dat, image4] =
      stage kind (I.Tools encoder rebuild decoder) builder body symbols dat image4
    stageWith _ _ = H.failH (unlines
      ["usage: stage-root-telemetry [root-milestones | root-task1 ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS | (root-startup | root-startup-receipt | root-startup-heap HEAP_BIN HEAP_SYMBOLS) INIT5 INIT5_SYMBOLS CONSTRUCTORS CONSTRUCTOR_SYMBOLS ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS | registration | root-owned-registration | (owned-registration | guarded-registration) APP_BIN APP_SYMBOLS] ENCODER REBUILD DECODER BUILD_SD BODY SYMBOLS CANONICAL_DAT CANONICAL_IMAGE4"
      ,"       stage-root-telemetry root-startup-resident IMAGE5_BIN IMAGE5_SYMBOLS PLAIN_BIN PLAIN_SYMBOLS PARENT_FFBOOT PARENT_FFSYS CANONICAL_DAT CANONICAL_IMAGE4"
      ,"       stage-root-telemetry root-startup-task60 TASK60_BIN TASK60_SYMBOLS PARENT_FFBOOT PARENT_FFSYS CANONICAL_DAT CANONICAL_IMAGE4"
      ,"       stage-root-telemetry cold-playback PARENT_FFBOOT PARENT_FFSYS PLAYBACK_BIN PLAYBACK_ELF"
      ,"       stage-root-telemetry cold-display PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 DISPLAY_BIN DISPLAY_SYMBOLS"
      ,"       stage-root-telemetry cold-guard PARENT_FFBOOT PARENT_FFSYS GUARD_BIN GUARD_SYMBOLS"
      ,"       stage-root-telemetry cold-render PARENT_FFBOOT PARENT_FFSYS RENDER_BIN RENDER_SYMBOLS"
      ,"       stage-root-telemetry cold-timer PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 TIMER_A_BIN TIMER_B_BIN TASK_STORAGE_BIN TASK_STORAGE_SYMBOLS"
      ,"       stage-root-telemetry cold-queues PARENT_FFBOOT PARENT_FFSYS K2_A_PREFIX"
      ,"       stage-root-telemetry cold-semaphores PARENT_FFBOOT PARENT_FFSYS K3_A_PREFIX"
      ,"       stage-root-telemetry cold-flags PARENT_FFBOOT PARENT_FFSYS K4_A_PREFIX"
      ,"       stage-root-telemetry cold-helpers PARENT_FFBOOT PARENT_FFSYS K5_A_PREFIX"
      ,"       stage-root-telemetry cold-helper-rows PARENT_FFBOOT PARENT_FFSYS K5_A_PREFIX K5_USB_ROWS_A_PREFIX [TWIN_FFBOOT]"
      ,"       stage-root-telemetry cold-own-first PARENT_FFBOOT PARENT_FFSYS K6_A_PREFIX"
      ,"       stage-root-telemetry cold-tasks PARENT_FFBOOT PARENT_FFSYS K7A_A_PREFIX"
      ,"       stage-root-telemetry cold-lifecycle PARENT_FFBOOT PARENT_FFSYS K7B_A_PREFIX [ADDRESS=OLD_BIN,NEW_BIN]..."
      ,"       stage-root-telemetry cold-records PARENT_FFBOOT PARENT_FFSYS K7C_A_PREFIX"
      ,"       stage-root-telemetry cold-witness PARENT_FFBOOT PARENT_FFSYS WITNESS_K_PREFIX"
      ,"       stage-root-telemetry cold-cyclic PARENT_FFBOOT PARENT_FFSYS K8_A_PREFIX"
      ,"       stage-root-telemetry cold-scheduler PARENT_FFBOOT PARENT_FFSYS K9_A_PREFIX"
      ,"       stage-root-telemetry cold-dispatch PARENT_FFBOOT PARENT_FFSYS K10_A_PREFIX"
      ,"       stage-root-telemetry cold-witness-control (withhold-2d | held-lock | nested-fault | timer-stopped | udf | prefetch-abort | core1-fault | core1-prefetch-abort | core1-prefetch-no-copy | core1-data-abort | core1-lock-abort | park-loop | stack-guard | handler-hang | terminal-off | core1-no-tick | nested-doorbell | irq-leave-open | irq-leave-hang | irq-leave-fault | irq-enter-refused | irq-doorbell-kept | irq-a-leave-open | irq-a-leave-hang) PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry (cold-journal-table | cold-journal-table-exception-words | cold-journal-table-outside-control | cold-journal-table-over-budget-control | cold-journal-table-exception-words-control) PARENT_FFBOOT PARENT_FFSYS FILE_SERVICE_ELF STAGE_MANIFEST..."
      ,"       stage-root-telemetry (cold-time-services | cold-task-creation | cold-kernel-wrappers | cold-start-up | cold-serial-port | cold-panel-task | cold-output-task | cold-loaded-areas | cold-input | cold-clocks | cold-adc | cold-clock-chip | cold-lamps | cold-television | cold-calendar | cold-key-sounds | cold-silent-sound | cold-development-drivers | cold-timer-channels | cold-image-statistics | cold-image-levels | cold-image-outputs) CANONICAL_IMAGE4 UNIT_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry (cold-image-input | cold-image-parameters | cold-image-page-11 | cold-image-sensor-supply | cold-window-converter) CANONICAL_IMAGE4 IMAGE5 UNIT_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry (cold-flicker-detector | cold-capture-floor | cold-exposure-evaluation | cold-exposure-light | cold-white-balance | cold-exposure-correction | cold-shot-balance | cold-shot-targets | cold-frame-measurement | cold-frame-evaluation | cold-frame-balance | cold-face-search | cold-image-sensor-clocks) CANONICAL_IMAGE5 UNIT_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry (cold-loader-services-a | cold-loader-services-b) CANONICAL_LOADER UNIT_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-clock-chip-sets-date CANONICAL_IMAGE4 OLD_ELF NEW_ELF PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-time-services-update CANONICAL_IMAGE4 OLD_ELF NEW_ELF PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-lamps-control (status-frames | fault | core1-fault) PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-task-creation-control (refuse-timer-task | core1-fault) PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-vectors VECTORS_A_ELF VECTORS_B_ELF VECTOR_WAIT_ELF OLD_SERVICE_ELF NEW_SERVICE_ELF PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-vectors-control (exit-stale-it | core0-exit-hang | core1-exit-hang) PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-loader-start LOADER_A FAILURE_BIN OLD_VECTORS_A_ELF NEW_VECTORS_A_ELF OLD_SERVICE_ELF NEW_SERVICE_ELF LOADER_START_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-peer-start LOADER_B OLD_VECTORS_A_ELF OLD_VECTORS_B_ELF NEW_VECTORS_A_ELF NEW_VECTORS_B_ELF PEER_START_ELF ROOT_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-journal-area OLD_SERVICE_ELF NEW_SERVICE_ELF PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT [(+|-)ROW_GROUP ...]"
      ,"       stage-root-telemetry cold-log-closed PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-held-loops PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-helper-check PARENT_FFBOOT PARENT_FFSYS WITNESS_CHECK_PREFIX"
      ,"       stage-root-telemetry lamp-frames FFBOOT"
      ,"       stage-root-telemetry cold-switch-off PARENT_FFBOOT PARENT_FFSYS OFF_PREFIX [IDLE_PARK_REPORT]"
       ,"       stage-root-telemetry cold-switch-off-control [reset] FFBOOT FFSYS"
      ,"       stage-root-telemetry cold-root-update OLD_LINK_PREFIX NEW_LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry compare-shot-twin BODY_LINK_PREFIX TWIN_LINK_PREFIX BODY_FFBOOT TWIN_FFBOOT"
      ,"       stage-root-telemetry compare-terminal-start FFBOOT TERMINAL_FFBOOT"
      ,"       stage-root-telemetry cold-terminal-off PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-root-test-start LINK_PREFIX PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-full-stack-control (armed | unarmed) FFBOOT FFSYS"
      ,"       stage-root-telemetry cold-switch-off-terminal FFBOOT FFSYS"
      ,"       stage-root-telemetry cold-idle-park PARENT_FFBOOT PARENT_FFSYS IDLE_PARK_BIN [IDLE_PARK_CORE1_BIN]"
      ,"       stage-root-telemetry idle-park-check STAGED_FFBOOT FFBOOT"
      ,"       stage-root-telemetry cold-idle-park-control (motor-fault | drive-fault | first-store-fault | last-store-fault | motor-held-lock | motor-held-lock-armed | motor-held-lock-reset | motor-held-domain-b) FFBOOT FFSYS"
      ,"       stage-root-telemetry cold-witness-update OLD_CHECK_PREFIX OLD_SPIN_PREFIX NEW_CHECK_PREFIX NEW_SPIN_PREFIX CHECKED_FFBOOT CHECKED_FFSYS STOCK_ROLE_FFBOOT"
      ,"       stage-root-telemetry cold-helper-check-control (loader-a-compare LOADER_A_MUTANTS_MEMORY_RUN | probe-without-it | probe-svc | tick-start-panic | core1-thumb-ticks | first-helper-svc) CHECKED_FFBOOT CHECKED_FFSYS"
      ,"       stage-root-telemetry cold-power-off-delay PARENT_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-nand-guards (none | nand | nand-backup) PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-nand-guards-control (write-pages | write-pages-dma | write-transfer | erase-block | erase-repeated | map-erase | fifo-control) GUARDED_FFBOOT GUARDED_FFSYS"
      ,"       stage-root-telemetry cold-core1-regions PARENT_FFBOOT PARENT_FFSYS CORE1_REGIONS_A_PREFIX [TWIN_FFBOOT]"
      ,"       stage-root-telemetry cold-clear-delay-control TURNS CHECKED_RT1_FFBOOT PARENT_FFSYS"
      ,"       stage-root-telemetry cold-runtime-helpers-update OLD_IMAGE4_PREFIX NEW_IMAGE4_PREFIX OLD_LOADER_A_PREFIX NEW_LOADER_A_PREFIX OLD_LOADER_B_PREFIX NEW_LOADER_B_PREFIX PARENT_FFBOOT PARENT_FFSYS TWIN_FFBOOT"
      ,"       stage-root-telemetry cold-runtime-helpers (all | without-early) PARENT_FFBOOT PARENT_FFSYS IMAGE4 CONTRACT4 IMAGE4_INTEGER_PREFIX LOADER_A CONTRACT_A LOADER_A_PREFIX LOADER_B CONTRACT_B LOADER_B_PREFIX [TWIN_FFBOOT]"
      ,"       stage-root-telemetry (cold-file-service | cold-journal-read-probe | cold-journal-write-probe) PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 FILE_SERVICE_ELF"
      ,"       stage-root-telemetry cold-journal-startup-probe PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 FILE_SERVICE_ELF PREPARED_CARD_PREFIX"
      ,"       stage-root-telemetry cold-journal-startup-workers PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 FILE_SERVICE_ELF PREPARED_CARD_PREFIX"
      ,"       stage-root-telemetry cold-journal-startup-control PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 FILE_SERVICE_ELF PREPARED_CARD_PREFIX"
      ,"       stage-root-telemetry cold-media PARENT_FFBOOT PARENT_FFSYS CANONICAL_IMAGE4 JPEG_BIN JPEG_ELF FILE_SERVICE_ELF [PREPARED_CARD_PREFIX]"])
