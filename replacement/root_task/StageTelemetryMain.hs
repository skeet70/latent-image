{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (foldM)
import Data.Aeson (encode, object, (.=))
import Data.Bits ((.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import qualified Emulation.Image4Staging as I
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.ChargerRefusal as Charger
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.FixedImage.Record as R
import qualified Replacement.Record5Staging as Record5
import qualified Replacement.RootTask.Artifact as Root
import qualified Replacement.StartupArtifact.Adapters as App
import qualified Replacement.StartupArtifact.Application as App
import qualified Replacement.StartupArtifact.Compose as App
import qualified Replacement.StartupArtifact.Contract as App
import qualified Replacement.StartupArtifact.Joins as App
import qualified Replacement.StartupArtifact.Stage as App
import qualified Replacement.StartupArtifact.Targets as App
import qualified Replacement.StartupArtifact.Types as App
import System.Directory (canonicalizePath)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode (ExitSuccess))
import System.FilePath ((</>))

data ChargerPolicy = StockCharger | RefuseCharger
data RegistrationService = Retained | OwnedAtRoot | Owned ChargerPolicy Root.LinkedAppCallback
data Initializers = StockInitializers | OwnedInitializers App.LinkedImage App.LinkedImage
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
outputName (RootMilestones (OwnedTask1 _ _ (OwnedInitializers _ _))) = "root-startup-sd"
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

applicationStage :: LinkKind -> I.Tools -> I.ScratchDirectory -> FilePath -> B.ByteString -> B.ByteString -> FilePath
  -> IO (B.ByteString, B.ByteString, [(Word32, B.ByteString, B.ByteString)])
applicationStage (RootMilestones (OwnedTask1 actor pump initializers)) tools scratch sourcePath _ _ result = do
  source <- App.loadCanonical tools scratch sourcePath
  ownedActor <- admitted (App.deriveTask1Actor source actor)
  ownedPump <- admitted (App.deriveApplicationPump source pump)
  additional <- case initializers of
    StockInitializers -> pure []
    OwnedInitializers init5 constructors -> sequence
      [admitted (App.deriveImage5Initializer source init5), admitted (App.deriveTaskConstructors source constructors)]
  joined <- admitted (App.compose App.registeredJoins source (ownedActor : ownedPump : additional))
  let before = App.canonicalTargets source
      after = App.compositionTargets joined
      carriers = App.contractCarriers joined
      slice targets target start size =
        B.take size (B.drop (fromIntegral (start - App.targetBase target)) (App.targetOf targets target))
      image5 = (`App.targetOf` App.Image5)
      permitted target = target == App.Image5 || (target == App.Image4 && not (null additional))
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
applicationStage _ _ _ _ dat image4 _ = pure (dat, image4, [])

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
  (initial, metadata) <- case kind of
    RootTrace -> do
      H.ensure (recordAddress == bssFirst && recordBytes == 0x6f00 && bssEnd == bssFirst + recordBytes) "linked trace storage leaves its zero extent"
      let bytes = B.replicate (fromIntegral recordBytes) 0
      pure (bytes, ["root_entry" .= hookSite kind, "initial_trace_sha256" .= sha bytes,
        "trace_address" .= recordAddress, "trace_bytes" .= recordBytes])
    RootMilestones _ -> do
      let bytes = B.concat (map U.putWord32 (0 : 1 : replicate 14 0))
      callback <- symbol "xm1_root_callback_witness"
      let pc = F.symbolAddress callback
          size = F.symbolSize callback
      H.ensure (recordBytes == 64 && recordAddress >= first && toInteger recordAddress + 64 == toInteger end
        && bssFirst == end && bssEnd == end && B.drop (fromIntegral (recordAddress - first)) body == bytes)
        "linked Root milestones are not the admitted Empty record"
      H.ensure (pc > first && size > 0 && toInteger pc + toInteger size <= toInteger recordAddress)
        "linked Root callback witness leaves its executable bank"
      let stockEntry = fromIntegral (hookSite kind - 0x61c400)
      H.ensure (B.take 4 body == B.take 4 (B.drop stockEntry image4))
        "linked Root save mask differs from the stock task frame"
      pure (bytes, ["root_entry" .= hookSite kind, "callback_entry" .= pc, "initial_record_sha256" .= sha bytes,
        "record_address" .= recordAddress, "record_bytes" .= recordBytes])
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
        "record_address" .= recordAddress, "record_bytes" .= recordBytes] ++ ownedEntry)
  hook <- checked (rootPublication kind entry)
  (base, startupImage4, startupChanges) <- applicationStage kind tools scratch sourcePath dat image4 result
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

main :: IO ()
main = getArgs >>= \args -> case args of
  "guarded-registration" : appBin : appSymbols : rest -> stageOwned RefuseCharger appBin appSymbols rest
  "owned-registration" : appBin : appSymbols : rest -> stageOwned StockCharger appBin appSymbols rest
  "registration" : rest -> stageWith (Registration Retained) rest
  "root-owned-registration" : rest -> stageWith (Registration OwnedAtRoot) rest
  "root-milestones" : rest -> stageWith (RootMilestones StockApplication) rest
  "root-task1" : rest -> stageTask1 StockInitializers rest
  "root-startup" : init5 : init5Symbols : constructors : constructorSymbols : rest -> do
    initializers <- OwnedInitializers <$> linked 0x10000 init5 init5Symbols <*> linked 0x10000 constructors constructorSymbols
    stageTask1 initializers rest
  rest -> stageWith RootTrace rest
  where
    linked size image symbols =
      App.LinkedImage <$> (App.ImageBytes <$> H.readRegular size image) <*> (App.SymbolBytes <$> H.readRegular 0x10000 symbols)
    stageTask1 initializers (actor : actorSymbols : pump : pumpSymbols : rest) = do
      application <- OwnedTask1 <$> linked 0x30000 actor actorSymbols <*> linked 0x10000 pump pumpSymbols <*> pure initializers
      stageWith (RootMilestones application) rest
    stageTask1 _ _ = H.failH "application staging requires ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS"
    stageOwned policy bin symbols rest = do
      app <- admitApp bin symbols
      stageWith (Registration (Owned policy app)) rest
    stageWith kind [encoder, rebuild, decoder, builder, body, symbols, dat, image4] =
      stage kind (I.Tools encoder rebuild decoder) builder body symbols dat image4
    stageWith _ _ = H.failH "usage: stage-root-telemetry [root-milestones | root-task1 ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS | root-startup INIT5 INIT5_SYMBOLS CONSTRUCTORS CONSTRUCTOR_SYMBOLS ACTOR ACTOR_SYMBOLS PUMP PUMP_SYMBOLS | registration | root-owned-registration | (owned-registration | guarded-registration) APP_BIN APP_SYMBOLS] ENCODER REBUILD DECODER BUILD_SD BODY SYMBOLS CANONICAL_DAT CANONICAL_IMAGE4"
