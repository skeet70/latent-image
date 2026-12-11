{-# LANGUAGE OverloadedStrings #-}

-- | file-service-observe observe --role stock|owned --update DAT --image4 ID4 --run JSON
--     --boot-rom ROM --adjustment-nand NAND [--card IMG] [--route KEY,...] [--chunk-ticks N] --output NEW_DIR
--     [--body BIN] (--bridge BRIDGE | --composed-elf ELF --composed-publications JSON)
--     [--trace-sites JSON] [--read-range [LOW,HIGH]]
--   file-service-observe compare STOCK_DIR OWNED_DIR OWNED_SYMBOLS OUTPUT_JSON
--
-- observe: fresh-boots the DAT with trace sites at the 29 file-service entries and
-- the media task's request workers, a write watch over the result slot, mediamsg session and
-- open set, and a fetch watch over the retired extents minus the entry veneer words. After
-- attach it presses the route keys (by default PLAY and the playback keys), idles a fixed budget
-- after each, and captures the screen. The budget is in instructions, or in board ticks with
-- --chunk-ticks.
--
-- BRIDGE launches the RAM-push bridge, which boots the DAT alone. A DAT that is a composed fixed image (#176), with
-- the file service owned or left stock, names its bank ELF and staged publications in place of BRIDGE and runs in
-- xm1-viewer's fresh-boot composed session: the guest must hold the unit rows and modal code at attach, each step's
-- fetch watch also covers the unit's stock bodies, which no step may fetch, and at the route's end the engine stack's
-- guard band must hold its paint and the unit must not have halted.
--
-- --trace-sites adds labelled sites (an object of hex address to label; a label replaces the observer's own at the
-- same address). --read-range watches a range for reads and writes from reset and in every step, and keeps each
-- step's whole watch reply in watches.jsonl.
--
-- compare: the calls whose return address lies outside the retired extents and the owned body
-- (`__fixed_body_start` to `__fixed_body_end` in OWNED_SYMBOLS) are the component's interface.
-- Their ordered entries with arguments up to each owned entry's arity, returns with r0..r3
-- except registers the stock entry clobbers or the caller does not read, worker entries with
-- r0..r3, the calls the component makes into the retained filesystem, path and media-state
-- services (arguments and the bytes they point at, and r0 on return unless it is a caller's
-- stack address), state snapshots, the
-- watched writes, the screens and the card's accepted writes, dirty sectors and final command
-- history must be equal, and the owned role must fetch nothing in the retired extents.
-- Registers left out are reported, not compared. Request payload bytes the stock posters leave
-- undefined are masked in snapshots, request reads and watched writes.
module Main (main) where

import Control.DeepSeq (rnf)
import Control.Exception (SomeException, bracket, displayException, try)
import Control.Monad (foldM, forM, forM_, replicateM, unless)
import Data.Aeson (Value (..), object, (.=))
import qualified Data.Aeson as A
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified Data.ByteString.Lazy.Char8 as BLC
import Data.IORef
import Data.List (isPrefixOf, sort)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Maybe (fromMaybe, isJust, mapMaybe)
import qualified Data.Text as T
import qualified Data.Vector as V
import Data.Word (Word32, Word8)
import Emulation.Sha256 (sha256File, sha256Hex)
import Emulation.WatchObservation (Tick (..))
import EmulatorUsb
import Emulation.BridgeBoot (BootNand (..), BridgeBoot (..), composedSessionBridge)
import Emulation.ComposedUnit (EngineStack (..), EngineStackReading (..), GuestMismatch (..), HaltSite (..), bindComposedImage, composedEngineStack, composedGuarded, composedGuestMismatch, composedHalt, composedImageJson, composedPresentationSites, engineStackReadingJson, haltRecordBytes, haltRecordJson, panicRecordJson, readEngineStack, readHaltRecord, readPanicRecord)
import Emulation.ModalObservation (modalStockBody)
import Emulation.WatchObservation (watchRangeBounds)
import Numeric (readHex, showHex)
import Replacement.FileService.ObserveSession (GuestRange (..), ObservedSite (..), Session (..), observationSpec, parseGuestRange, sessionCommand, watchBegin)
import Replacement.FileService.Payload (payloadDefined)
import qualified Replacement.FixedImage.Layout as Layout
import System.Directory (createDirectory, doesPathExist, makeAbsolute)
import System.Environment (getArgs, getExecutablePath)
import System.Exit (exitFailure)
import System.FilePath ((</>))
import System.IO (BufferMode (..), IOMode (..), hFlush, hSetBuffering, stdout, withBinaryFile)

data Role = Stock | Owned deriving (Eq)

roleName :: Role -> T.Text
roleName Stock = "stock"
roleName Owned = "owned"

newtype Address = Address Word32 deriving (Eq, Ord)

data Entry = Entry {entryAddress :: Address, entryName :: String}

data Worker = Worker {workerCode :: Word32, workerAddress :: Address}

-- | A half-open guest address range.
data Span = Span Address Address

-- | Boots the DAT through a named bridge launcher, or in xm1-viewer's composed session for a bank ELF and its staged
-- publications.
data Launch = LaunchBridge FilePath | LaunchComposed FilePath FilePath

data Inputs = Inputs
  { inputRole :: Role
  , inputUpdate :: FilePath
  , inputImage4 :: FilePath
  , inputRun :: FilePath
  , inputRom :: FilePath
  , inputNand :: FilePath
  , inputCard :: Maybe FilePath
  , inputLaunch :: Launch
  , inputOutput :: FilePath
  , inputChunkTicks :: Maybe Tick
  , inputRoute :: [CrawlKey]
  , inputBody :: Maybe FilePath
  , inputTraceSites :: Maybe FilePath
  , inputReadRange :: Maybe GuestRange
  }

entries :: [Entry]
entries =
  [ Entry (Address a) n
  | (a, n) <-
      [ (0x71bc2c, "result_acquire"), (0x71bc6c, "result_release"), (0x71bc90, "result_wait")
      , (0x71be74, "read"), (0x71bfe0, "write"), (0x71c134, "close"), (0x71c2b0, "open")
      , (0x71c634, "result_done"), (0x71c648, "open_async"), (0x71c670, "open_wait")
      , (0x71c6a4, "open_unflagged"), (0x71c6c8, "open_unflagged_wait"), (0x71c6fc, "read_async")
      , (0x71c720, "read_wait"), (0x71c75c, "write_async"), (0x71c780, "write_wait")
      , (0x71c7bc, "close_async"), (0x71c7e0, "close_wait"), (0x71d450, "translate")
      , (0x71ddf0, "media_ready"), (0x71ea34, "map_bind"), (0x71eaac, "map_unbind")
      , (0x71eb28, "map_lookup"), (0x71ef18, "tag_allocate"), (0x71eff4, "tag_release")
      , (0x71fde4, "post"), (0x71fe7c, "media_task"), (0x721578, "route"), (0x7217f0, "intercept")
      ]
  ]

-- | The entries of the 34 owned request workers, all of the worker table; their entry words are
-- veneers.
workerVeneers :: [Word32]
workerVeneers =
  [ 0x7115a4, 0x7116e4, 0x711768, 0x711840, 0x7118fc, 0x7119b0, 0x711b50, 0x711bc8, 0x711ea4
  , 0x711f58, 0x7120d8, 0x7122dc, 0x7123b4, 0x712580, 0x712700, 0x7127e0, 0x715a58, 0x715de4
  , 0x718a8c, 0x718de4, 0x719098, 0x719614, 0x71a834, 0x71a8a0, 0x71b8c0, 0x71b9b0, 0x71ded4
  , 0x71e3a4, 0x71e550, 0x71e828, 0x71e8c4, 0x71eca4, 0x71edbc, 0x71f134
  ]

retired :: [Span]
retired =
  [ Span (Address s) (Address e)
  | (s, e) <-
      [ (0x7115a4, 0x7118fc), (0x71bc2c, 0x71bcc8), (0x71be74, 0x71c504), (0x71c634, 0x71c81c)
      , (0x71d450, 0x71d66c), (0x71ddf0, 0x71ded4), (0x71ea34, 0x71eba0), (0x71eca4, 0x71edbc)
      , (0x71ef18, 0x71f078), (0x71f078, 0x71f418), (0x71fde4, 0x71fe2c), (0x71fe7c, 0x71ff3c)
      , (0x721108, 0x721744), (0x7217f0, 0x721834)
      , (0x7118fc, 0x712890), (0x715a58, 0x715b34), (0x715de4, 0x715f0c), (0x718a8c, 0x71985c)
      , (0x71a834, 0x71a93c), (0x71b8c0, 0x71b9e8), (0x71ded4, 0x71df20), (0x71e3a4, 0x71e6f0)
      , (0x71e828, 0x71e960), (0x71edbc, 0x71ef18)
      ]
  ]

-- | The retained filesystem, path and media-state services the workers submit work to, and
-- the pointed bytes each call's arguments name. Registers holding the caller's stack
-- addresses are left out; their bytes are captured instead.
data Backend = Backend {backendName :: String, backendArguments :: [T.Text], backendReads :: [Value]}

backends :: [(Word32, Backend)]
backends =
  [ (0x701634, Backend "fs_open" ["r1", "r2", "r3"] [readSpec (register 0) 48])
  , (0x6ff000, Backend "fs_write" ["r0", "r1", "r2"] [readSpec (register 1) 64])
  , (0x6ff138, Backend "fs_seek" ["r0", "r1", "r2", "r3"] [readSpec (register 13) 4])
  , (0x6ffff4, Backend "fs_close" ["r0"] [])
  , (0x6ffdcc, Backend "fs_close_named" ["r0", "r1", "r2"] [readSpec (register 2) 20])
  , (0x6ffb10, Backend "fs_close_entry" ["r0", "r1", "r2", "r3"] [readSpec (register 2) 20, readSpec (register 3) 12])
  , (0x6ffc68, Backend "fs_release" ["r0"] [])
  , (0x71e960, Backend "cache_claim" [] [])
  , (0x71e9ec, Backend "cache_release" ["r0"] [])
  , (0x71d66c, Backend "media_refresh" ["r0", "r1"] [])
  , (0x71141c, Backend "after_written_close" ["r0"] [])
  , (0x71985c, Backend "rescan" [] [])
  , (0x71565c, Backend "register_written" ["r0"] [readSpec (register 1) 48])
  , (0x7160b8, Backend "parse_path" ["r1"] [readSpec (register 1) 64])
  , (0x715f0c, Backend "directory_slot" ["r0"] [])
  , (0x71543c, Backend "split_path" ["r0"] [readSpec (register 13) 4])
  , (0x712dac, Backend "directory_number" ["r1"] [readSpec (register 0) 32])
  , (0x716184, Backend "make_directory" ["r0", "r1"] [])
  , (0x7004b0, Backend "find_first_entry" ["r3"] [readSpec (register 0) 32, readSpec (register 1) 16, readSpec (register 2) 80])
  , (0x70e664, Backend "fill_memory" ["r0", "r1", "r2"] [])
  , (0x70e650, Backend "little_endian" ["r0"] [])
  , (0x71d214, Backend "format_timestamp" ["r2"] [readSpec (register 1) 4])
  , (0x70ec84, Backend "device_for_letter" ["r0"] [])
  , (0x71f4b8, Backend "volume_record" ["r0"] [])
  , (0x71f4d8, Backend "volume_release" ["r0"] [])
  , (0x71f418, Backend "volume_switch" ["r0", "r1"] [])
  , (0x6fae80, Backend "set_level" ["r0", "r1"] [])
  , (0x6f535c, Backend "flagged_prepare" [] [])
  , (0x71f7dc, Backend "volume_attach" [] [readSpec (register 0) 12, readSpec (registerWord 0 8) 0x44])
  , (0x71fcbc, Backend "volume_reattach" [] [readSpec (register 0) 12, readSpec (registerWord 0 8) 0x44])
  , (0x719de0, Backend "catalog_rebuild" ["r0", "r1"] [])
  , (0x6f5330, Backend "flagged_select" ["r0", "r1"] [])
  , (0x71a93c, Backend "catalog_find" ["r0", "r1", "r2", "r3"] [readSpec (register 13) 8, readSpec (registerWord 13 0) 48, readSpec (registerWord 13 4) 188])
  , (0x71d1b8, Backend "path_wildcard" ["r0"] [])
  , (0x714940, Backend "entry_update" ["r0", "r2", "r3"] [readSpec (register 1) 16, readSpec (register 13) 8])
  , (0x713ef4, Backend "entry_update_one" ["r0", "r2", "r3"] [readSpec (register 1) 16, readSpec (register 13) 8])
  , (0x701090, Backend "volume_geometry" ["r0"] [])
  , (0x7012a0, Backend "volume_flag" ["r0"] [])
  , (0x7012c0, Backend "volume_units" ["r0"] [])
  , (0x6feeec, Backend "fs_read" ["r0", "r1", "r2"] [])
  , (0x7111c4, Backend "local_record" [] [])
  , (0x6aa4ec, Backend "local_size" ["r0"] [])
  , (0x6aa52c, Backend "local_read" ["r0", "r1", "r2", "r3"] [readSpec (register 13) 4])
  , (0x7111e0, Backend "local_position" ["r0"] [])
  ]

backendCapture :: Backend -> Value
backendCapture backend = object ["entry" .= backendReads backend, "returns" .= ([] :: [Value])]

-- | The owned body's extent in the fixed image.
readBody :: FilePath -> IO Span
readBody path = do
  rows <- map words . lines <$> readFile path
  let symbol name = [a | [address, _, _, n] <- rows, n == name, [(a, "")] <- [readHex address]]
  case (symbol "__fixed_body_start", symbol "__fixed_body_end") of
    ([s], [e]) | s < e -> pure (Span (Address s) (Address e))
    _ -> ioError (userError (path ++ " does not hold one __fixed_body_start below one __fixed_body_end"))

resultSlot, sessionAndOpenSet :: Span
resultSlot = Span (Address 0x910134) (Address 0x910140)
sessionAndOpenSet = Span (Address 0x910218) (Address 0x9102e0)

image4Base, workerTable :: Word32
image4Base = 0x61c400
workerTable = 0x814740

-- | The default route: playback opens DSCF3097 first; LEFT, LEFT, RIGHT, RIGHT then reads 3096,
-- 3095, 3096, 3097.
playbackRoute :: [CrawlKey]
playbackRoute = [KeyPlay, KeyLeft, KeyLeft, KeyRight, KeyRight]

-- | The stock bridge session releases the power hold between 784M and 874M instructions after
-- reset; attach is at about 399M and one playback file's open, reads and close finish within 13M.
settleChunks, finalChunks :: Int
settleChunks = 2
finalChunks = 2

chunkInstructions :: Int
chunkInstructions = 20000000

hitLimit, watchLimit :: Int
hitLimit = 4000000
watchLimit = 1048576

inside :: Span -> Word32 -> Bool
inside (Span (Address s) (Address e)) a = s <= a && a < e

fetchSpans :: [Span]
fetchSpans = concatMap split retired
  where
    veneers = [a | Entry (Address a) _ <- entries] ++ workerVeneers
    split (Span (Address s) (Address e)) = go s (sort [v | v <- veneers, s <= v, v < e])
      where
        go from [] = [Span (Address from) (Address e) | from < e]
        go from (v : vs) = [Span (Address from) (Address v) | from < v] ++ go (v + 4) vs

hexWord :: Word32 -> String
hexWord w = "0x" ++ showHex w ""

spanValue :: Span -> Value
spanValue (Span (Address s) (Address e)) = A.toJSON [s, e]

need :: Bool -> String -> IO ()
need condition message = unless condition (ioError (userError message))

field :: T.Text -> Value -> Value
field name (Object fields) = fromMaybe Null (KM.lookup (K.fromText name) fields)
field _ _ = Null

textOf :: Value -> Maybe String
textOf (String t) = Just (T.unpack t)
textOf _ = Nothing

hexValue :: Value -> Maybe Word32
hexValue (String t) | Just digits <- T.stripPrefix "0x" t, [(v, "")] <- readHex (T.unpack digits) = Just v
hexValue (Number n) = Just (truncate n)
hexValue _ = Nothing

arrayOf :: Value -> [Value]
arrayOf (Array values) = V.toList values
arrayOf _ = []

readWorkers :: B.ByteString -> IO [Worker]
readWorkers image = do
  let word offset = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index image (offset + i))) 0 [0 .. 3] :: Word32
      start = fromIntegral (workerTable - image4Base)
      rows = takeWhile ((/= 0) . fst) [(word (start + 8 * i), word (start + 8 * i + 4)) | i <- [0 ..]]
  need (B.length image > start + 8 * 64) "image 4 does not hold the worker table"
  let workers = [Worker code (Address address) | (code, address) <- rows]
  need (length workers == 34) "the media task's worker table does not hold 34 rows"
  pure workers

-- | The owned body's load address: the origin of `OWNED_FIXED`.
ownedBodyBase :: Word32
ownedBodyBase = Layout.imageBase + Layout.headerBytes

-- | The A32 `bl 0x4d978` instructions inside EXTENT of BYTES loaded at BASE.
divideCalls :: Word32 -> B.ByteString -> Span -> [Word32]
divideCalls base bytes (Span (Address start) (Address end)) =
  [ a
  | a <- [max base start, max base start + 4 .. end - 4]
  , let offset = fromIntegral (a - base)
  , offset + 4 <= B.length bytes
  , let w = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + i))) 0 [0 .. 3] :: Word32
  , w `shiftR` 28 /= 0xf && (w `shiftR` 24) .&. 0xf == 0xb
  , let imm = w .&. 0xffffff
        displacement = (if imm .&. 0x800000 /= 0 then imm .|. 0xff000000 else imm) `shiftL` 2
  , a + 8 + displacement == 0x4d978
  ]

noCapture :: Value
noCapture = object ["entry" .= ([] :: [Value]), "returns" .= ([] :: [Value])]

-- * Observation

parseInputs :: [String] -> IO Inputs
parseInputs arguments = do
  pairs <- collect arguments
  let values = M.fromList pairs
      names = ["role", "update", "image4", "run", "boot-rom", "adjustment-nand", "output"]
      optional = ["card", "route", "chunk-ticks", "body", "bridge", "composed-elf", "composed-publications", "trace-sites", "read-range"]
  need (length pairs == M.size values && M.keys (foldr M.delete values optional) == sort names) "observe requires each of --role --update --image4 --run --boot-rom --adjustment-nand --output once, and at most one --card, --route, --chunk-ticks, --body, --bridge, --composed-elf, --composed-publications, --trace-sites and --read-range"
  role <- case values M.! "role" of
    "stock" -> pure Stock
    "owned" -> pure Owned
    _ -> ioError (userError "--role must be stock or owned")
  chunkTicks <- case M.lookup "chunk-ticks" values of
    Nothing -> pure Nothing
    Just text | [(ticks, "")] <- reads text, ticks > 0 -> pure (Just (Tick ticks))
    Just _ -> ioError (userError "--chunk-ticks must be a positive board-tick count")
  keys <- case M.lookup "route" values of
    Nothing -> pure playbackRoute
    Just text -> mapM crawlKey (splitOn text)
  launch <- case (M.lookup "bridge" values, M.lookup "composed-elf" values, M.lookup "composed-publications" values) of
    (Just bridge, Nothing, Nothing) -> pure (LaunchBridge bridge)
    (Nothing, Just elf, Just publications) -> pure (LaunchComposed elf publications)
    _ -> ioError (userError "observe takes --bridge, or for a composed image --composed-elf and --composed-publications in its place")
  readRange <- traverse (either (ioError . userError . ("--read-range: " ++)) pure . parseGuestRange) (M.lookup "read-range" values)
  pure
    Inputs
      { inputRole = role, inputUpdate = values M.! "update", inputImage4 = values M.! "image4"
      , inputRun = values M.! "run", inputRom = values M.! "boot-rom", inputNand = values M.! "adjustment-nand"
      , inputCard = M.lookup "card" values, inputLaunch = launch, inputOutput = values M.! "output"
      , inputChunkTicks = chunkTicks
      , inputRoute = keys, inputBody = M.lookup "body" values
      , inputTraceSites = M.lookup "trace-sites" values, inputReadRange = readRange
      }
  where
    collect [] = pure []
    collect (('-' : '-' : key) : value : rest) = ((key, value) :) <$> collect rest
    collect _ = ioError (userError "options require --name value")
    splitOn text = case break (== ',') text of
      (key, ',' : rest) -> key : splitOn rest
      (key, _) -> [key]
    crawlKey wire = case [key | key <- [minBound .. maxBound], crawlKeyWire key == wire] of
      [key] -> pure key
      _ -> ioError (userError ("--route names an unknown key: " ++ wire))

readSpec :: Value -> Int -> Value
readSpec base count = object ["base" .= base, "count" .= count]

register :: Int -> Value
register r = object ["register" .= r]

registerWord :: Int -> Int -> Value
registerWord r offset = object ["register-word" .= object ["register" .= r, "offset" .= offset]]

-- | Entry reads (path strings, stack arguments, request headers) and reads at return (a
-- blocking read's buffer).
entryCapture :: String -> Value
entryCapture name = object ["entry" .= entryReads, "returns" .= returnReads]
  where
    stackArguments = readSpec (register 13) 8
    header = [readSpec (register 0) 12, readSpec (registerWord 0 8) 32]
    entryReads :: [Value]
    entryReads = case name of
      "open" -> [readSpec (register 1) 64, stackArguments]
      "read" -> [stackArguments]
      "write" -> [stackArguments]
      "close" -> [stackArguments]
      "open_async" -> [readSpec (register 1) 64]
      "open_unflagged" -> [readSpec (register 1) 64]
      "open_wait" -> [readSpec (register 0) 64]
      "open_unflagged_wait" -> [readSpec (register 0) 64]
      "post" -> header
      _ -> []
    returnReads :: [Value]
    returnReads = case name of
      "read" -> [readSpec (register 3) 64]
      "read_wait" -> [readSpec (register 2) 64]
      _ -> []

workerCapture :: Value
workerCapture = object ["entry" .= [readSpec (register 0) 12, readSpec (registerWord 0 8) 32], "returns" .= ([] :: [Value])]

stateReads :: Value
stateReads = A.toJSON [[s, e - s] | Span (Address s) (Address e) <- [resultSlot, sessionAndOpenSet]]

-- | The result slot, the session and open set, and the tag map, tag slots, sequence and
-- context pointer.
writeSpans :: [Span]
writeSpans = [resultSlot, sessionAndOpenSet, Span (Address 0x910140) (Address 0x910208)]

-- | Fetch records per retired extent and per PC; write records without the role-specific PC,
-- instruction count and tick.
watchSummary :: Value -> Value
watchSummary watch =
  object
    [ "violation" .= field "violation" watch
    , "record_count" .= length records
    , "fetch_count" .= length fetches
    , "fetches_by_extent" .= object [K.fromString (hexWord s) .= n | (Span (Address s) _, n) <- byExtent, n > 0]
    , "fetches_by_pc" .= object [K.fromString (hexWord pc) .= n | (pc, n) <- M.toList byPc]
    , "writes" .= [object ["address" .= field "address" r, "size" .= field "size" r, "before" .= field "before" r, "value" .= field "value" r, "source" .= field "source" r, "core" .= field "core" r] | r <- writes]
    ]
  where
    records = arrayOf (field "records" watch)
    fetches = [r | r <- records, field "source" r == String "cpu-fetch"]
    writes = [r | r <- records, field "source" r /= String "cpu-fetch", field "source" r /= String "cpu-read"]
    fetchAddresses = mapMaybe (hexValue . field "address") fetches
    byExtent = [(extent, length (filter (inside extent) fetchAddresses)) | extent <- retired]
    byPc = M.fromListWith (+) [(a, 1 :: Int) | a <- fetchAddresses]

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  arguments <- getArgs
  case arguments of
    ("observe" : rest) -> parseInputs rest >>= observeMain
    ["compare", stock, owned, symbols, output] -> compareMain stock owned symbols output
    _ -> ioError (userError "usage: file-service-observe observe OPTIONS | compare STOCK_DIR OWNED_DIR OWNED_SYMBOLS OUTPUT_JSON")

observeMain :: Inputs -> IO ()
observeMain inputs = do
  exists <- doesPathExist (inputOutput inputs)
  need (not exists) "--output must be new"
  directory <- makeAbsolute (inputOutput inputs)
  createDirectory directory
  receipt <- newIORef KM.empty
  let record key value = modifyIORef' receipt (KM.insert key value)
      save status = do
        fields <- readIORef receipt
        BL.writeFile (directory </> "receipt.json") (A.encode (Object (KM.insert "outcome" status fields)) <> "\n")
  outcome <- try (observe inputs directory record)
  case outcome of
    Right () -> save (object ["status" .= ("completed" :: T.Text)])
    Left failure -> do
      save (object ["status" .= ("refused" :: T.Text), "error" .= displayException (failure :: SomeException)])
      putStrLn (displayException failure)
      exitFailure

observe :: Inputs -> FilePath -> (K.Key -> Value -> IO ()) -> IO ()
observe inputs directory record = do
  let launch = case inputLaunch inputs of
        LaunchBridge bridge -> [("bridge", bridge)]
        LaunchComposed elf publications -> [("bridge", composedSessionBridge), ("composed-elf", elf), ("composed-publications", publications)]
      named = [("update", inputUpdate inputs), ("image4", inputImage4 inputs), ("run", inputRun inputs), ("boot-rom", inputRom inputs)
              ,("adjustment-nand", inputNand inputs)] ++ launch ++ [("card", card) | Just card <- [inputCard inputs]]
              ++ [("body", body) | Just body <- [inputBody inputs]]
              ++ [("trace-sites", sites) | Just sites <- [inputTraceSites inputs]]
  paths <- M.fromList <$> mapM (\(name, path) -> (,) name <$> makeAbsolute path) named
  bindings <- forM (M.toList paths) $ \(name, path) -> do
    digest <- sha256File path
    pure (K.fromString name .= object ["path" .= path, "sha256" .= sha256Hex digest])
  observer <- getExecutablePath
  observerDigest <- sha256File observer
  record "schema" (Number 1)
  record "role" (String (roleName (inputRole inputs)))
  record "inputs" (object (bindings ++ ["observer" .= object ["path" .= observer, "sha256" .= sha256Hex observerDigest]]))
  image4 <- B.readFile (paths M.! "image4")
  workers <- readWorkers image4
  calls <- case (inputRole inputs, M.lookup "body" paths) of
    (Stock, Nothing) -> pure (concat [divideCalls image4Base image4 extent | extent <- retired])
    (Owned, Just path) -> do
      owned <- B.readFile path
      pure (divideCalls ownedBodyBase owned (Span (Address ownedBodyBase) (Address (ownedBodyBase + fromIntegral (B.length owned)))))
    _ -> ioError (userError "--body is required for the owned role and refused for stock")
  record "divide_calls" (A.toJSON (map hexWord calls))
  composed <- case (M.lookup "composed-elf" paths, M.lookup "composed-publications" paths) of
    (Just elf, Just publications) -> do
      image <- bindComposedImage <$> B.readFile elf <*> B.readFile publications
      either (ioError . userError . ("composed image: " ++)) (\bound -> Just bound <$ record "composed" (composedImageJson bound)) image
    _ -> pure Nothing
  traced <- case M.lookup "trace-sites" paths of
    Nothing -> pure []
    Just path -> loadJson path >>= \value -> case value of
      Object labels -> forM (KM.toList labels) $ \(address, label) -> case (hexValue (String (K.toText address)), label) of
        (Just a, String text) -> pure (ObservedSite a (T.unpack text) Nothing)
        _ -> ioError (userError "--trace-sites maps 0x addresses to labels")
      _ -> ioError (userError "--trace-sites maps 0x addresses to labels")
  let unitBodies = [Span (Address (fromIntegral low)) (Address (fromIntegral high))
                   | image <- maybe [] pure composed, range <- composedGuarded image ++ [modalStockBody], let (low, high) = watchRangeBounds range]
  let sites =
        [(entryAddress e, "fs:" ++ entryName e, entryCapture (entryName e)) | e <- entries]
          ++ [(workerAddress w, "worker:" ++ hexWord (workerCode w), workerCapture) | w <- workers]
          ++ [(Address a, "backend:" ++ backendName b, backendCapture b) | (a, b) <- backends]
          ++ concat [[(Address a, "divide-call:" ++ hexWord a, noCapture), (Address (a + 4), "divide-return:" ++ hexWord a, noCapture)] | a <- calls]
      guestRange (Span (Address s) (Address e)) = GuestRange s e
      readRanges = maybe [] pure (inputReadRange inputs)
      spec = observationSpec ([ObservedSite a label (Just (stateReads, capture)) | (Address a, label, capture) <- sites] ++ traced)
        hitLimit (map guestRange writeSpans) (map guestRange (fetchSpans ++ unitBodies)) readRanges watchLimit
      specPath = directory </> "spec.json"
      watch = watchBegin watchLimit (map guestRange writeSpans) (map guestRange (fetchSpans ++ unitBodies)) readRanges
      boot = BridgeBoot
        { bootRunDocument = paths M.! "run", bootRom = paths M.! "boot-rom", bootDat = paths M.! "update"
        , bootNand = AdjustmentNand (paths M.! "adjustment-nand"), bootOutput = directory, bootCheckpoints = directory </> "unused-checkpoints"
        , bootFresh = True, bootCard = M.lookup "card" paths, bootPresentation = Nothing, bootSdRamImage = Nothing }
      session = maybe (NamedBridge (paths M.! "bridge")) (ComposedSession . composedPresentationSites) composed
      (executable, bridgeArguments) = sessionCommand session boot specPath
      keepWatch observed = unless (null readRanges) (BL.appendFile (directory </> "watches.jsonl") (A.encode observed <> "\n"))
  BL.writeFile specPath (A.encode spec <> "\n")
  record "workers" (A.toJSON [object ["code" .= workerCode w, "address" .= a] | w <- workers, let Address a = workerAddress w])
  record "route" (A.toJSON (map crawlKeyWire (inputRoute inputs)))
  record "budget" (object (["settle_chunks" .= settleChunks, "final_chunks" .= finalChunks] ++ maybe ["chunk_instructions" .= chunkInstructions] (\t -> ["chunk_ticks" .= tickValue t]) (inputChunkTicks inputs)))
  steps <- newIORef []
  unitFetches <- newIORef (0 :: Int)
  cursor <- newIORef (0 :: Int)
  withBinaryFile (directory </> "hits.jsonl") WriteMode $ \hits -> do
    let drain emulator = do
          start <- readIORef cursor
          reply <- emulatorTraceHitsPage emulator start 65536
          let values = arrayOf (field "hits" reply)
          forM_ values (\value -> BL.hPut hits (A.encode value <> "\n"))
          let end = start + length values
          writeIORef cursor end
          hFlush hits
          case field "count" reply of
            Number total | end < truncate total -> drain emulator
            _ -> pure end
        idle emulator count = replicateM count $ do
          ran <- case inputChunkTicks inputs of
            Nothing -> emulatorBridgeCommand emulator (object ["command" .= ("idle" :: T.Text), "instructions" .= chunkInstructions])
            Just ticks -> emulatorIdleTicks emulator ticks
          media <- emulatorBridgeCommand emulator (object ["command" .= ("media-state" :: T.Text)])
          pure (object ["idle" .= ran, "media" .= media])
        saveSteps = BL.writeFile (directory </> "steps.json") . A.encode . reverse =<< readIORef steps
    bracket (startEmulator executable directory bridgeArguments (\_ -> pure (Nothing, ()))) (\(emulator, _, ()) -> stopEmulator emulator) $ \(emulator, start, ()) -> do
      need (bootStart start == FreshBootStart) "bridge did not fresh boot"
      record "emulator_start" (startRecord start)
      forM_ composed $ \image -> composedGuestMismatch (emulatorReadMemory emulator) image >>= \mismatch -> case mismatch of
        Just (UnpublishedRows rows) -> ioError (userError ("composed guest lacks the unit rows at " ++ unwords (map hexWord rows)))
        Just (ModalSourceDiffers address) -> ioError (userError ("composed guest modal code at " ++ hexWord address ++ " differs from the bank ELF"))
        Nothing -> pure ()
      attached <- drain emulator
      reset <- B.readFile (directory </> "reset-observation.json") >>= either (ioError . userError) pure . A.eitherDecodeStrict'
      let segments = arrayOf (field "segments" reset)
      record "reset_segments" (A.toJSON [object ["phase" .= field "phase" s, "instructions" .= field "instructions" s, "hits_end" .= field "hits_end" s, "watch" .= watchSummary (field "watch" s)] | s <- segments])
      let beforeAttach = sum [unitFetchCount unitBodies (field "watch" s) | s <- segments]
      record "unit_stock_fetches_before_attach" (A.toJSON beforeAttach)
      writeIORef unitFetches beforeAttach
      record "hits_at_attach" (A.toJSON attached)
      shot <- emulatorCapture emulator "attached"
      record "attached_screen" shot
      forM_ (zip [1 :: Int ..] (inputRoute inputs)) $ \(index, key) -> do
        first <- readIORef cursor
        _ <- emulatorBridgeCommand emulator watch
        press <- emulatorBridgeCommand emulator (object ["command" .= ("key" :: T.Text), "key" .= crawlKeyWire key])
        settled <- idle emulator settleChunks
        observed <- emulatorWatchEnd emulator
        modifyIORef' unitFetches (+ unitFetchCount unitBodies observed)
        keepWatch observed
        last' <- drain emulator
        screen <- emulatorCapture emulator ("step-" ++ show index)
        state <- emulatorBridgeCommand emulator (object ["command" .= ("ui-state" :: T.Text)])
        modifyIORef' steps (object
          [ "step" .= index, "key" .= crawlKeyWire key, "hits" .= [first, last'], "press" .= press, "idle" .= settled
          , "watch" .= watchSummary observed, "screen" .= screen, "ui_state" .= state ] :)
        saveSteps
        putStrLn ("step " ++ show index ++ " " ++ crawlKeyWire key ++ " hits " ++ show (last' - first))
      first <- readIORef cursor
      _ <- emulatorBridgeCommand emulator watch
      settled <- idle emulator finalChunks
      observed <- emulatorWatchEnd emulator
      modifyIORef' unitFetches (+ unitFetchCount unitBodies observed)
      keepWatch observed
      last' <- drain emulator
      screen <- emulatorCapture emulator "final"
      modifyIORef' steps (object ["step" .= (length (inputRoute inputs) + 1), "key" .= Null, "hits" .= [first, last'], "idle" .= settled, "watch" .= watchSummary observed, "screen" .= screen] :)
      saveSteps
      record "hit_count" (A.toJSON last')
      forM_ composed $ \image -> do
        let stack = composedEngineStack image
            halt = composedHalt image
        reading <- readEngineStack stack <$> emulatorReadMemory emulator (stackBottom stack) (fromIntegral (stackTop stack - stackBottom stack))
        halted <- readHaltRecord <$> emulatorReadMemory emulator (haltRecord halt) (fromIntegral haltRecordBytes)
        panicked <- readPanicRecord <$> emulatorReadMemory emulator (haltPanicRecord halt) (fromIntegral haltRecordBytes)
        fetched <- readIORef unitFetches
        record "unit_stock_fetch_count" (A.toJSON fetched)
        record "engine_stack" (either (\problem -> object ["problem" .= problem]) (engineStackReadingJson stack) reading)
        record "halt" (either (\problem -> object ["problem" .= problem]) haltRecordJson halted)
        record "panic" (either (\problem -> object ["problem" .= problem]) panicRecordJson panicked)
        need (fetched == 0) (show fetched ++ " fetches into the composed unit's stock bodies")
        need (either (const False) stackBandIntact reading) "the composed engine stack's guard band was written or unread"
        need (either (const False) (== Nothing) halted) "the composed unit halted or its halt record is unread"
        need (either (const False) (== Nothing) panicked) "the bank panicked or its panic record is unread"

-- | A watch's fetch records inside the composed unit's stock bodies.
unitFetchCount :: [Span] -> Value -> Int
unitFetchCount bodies watch = length
  [ () | r <- arrayOf (field "records" watch), field "source" r == String "cpu-fetch"
  , Just physical <- [hexValue (field "physical" r)], any (`inside` physical) bodies ]

-- * Comparison

-- | `eventDead` holds the registers left out of `eventValue`.
data Event = Event {eventKind :: String, eventName :: String, eventExternal :: Bool, eventValue :: Value, eventDead :: Value}

entryNames :: M.Map Word32 String
entryNames = M.fromList [(a, entryName e) | e <- entries, let Address a = entryAddress e]

-- | Return addresses inside the retired extents or the owned body belong to the component.
external :: Span -> Word32 -> Bool
external body address = not (any (`inside` address) (body : retired))

-- | Registers the stock entry body, with its direct callees, writes on some path, at the stock
-- addresses listed. A caller compiled against that body, under the AAPCS or with
-- interprocedural register allocation, cannot read them after the call returns.
clobbered :: String -> [T.Text]
clobbered name = case name of
  "open_async" -> ["r1", "r2", "r3"] -- 0x71c478, 0x71c498 (open), 0x71c654
  "read_async" -> ["r1", "r2", "r3"] -- 0x71bec4, 0x71bf70, 0x71bed4 (read)
  "close_async" -> ["r1", "r2", "r3"] -- 0x71c248, 0x71c250, 0x71c238 (close)
  "translate" -> ["r1"] -- 0x71d50c
  "media_ready" -> ["r1", "r2", "r3"] -- 0x71de38, 0x71de10, 0x71ddf8
  "map_bind" -> ["r1", "r2", "r3"] -- 0x71ea6c, 0x71ea60, 0x71ea4c
  "map_unbind" -> ["r1", "r2", "r3"] -- 0x71eadc, 0x71ead0, 0x71eabc
  "map_lookup" -> ["r1", "r2", "r3"] -- 0x71eb5c, 0x71eb50, 0x71eb3c
  "tag_release" -> ["r1", "r2", "r3"] -- 0x71f008, 0x71f02c, 0x71f018
  "route" -> ["r1", "r2", "r3"] -- 0x721668, 0x72166c, 0x721580
  "post" -> ["r1", "r2", "r3"] -- 0x71fe1c, 0x725058 (send), 0x71fdf0
  "intercept" -> ["r2", "r3"] -- 0x721820, 0x7217f8
  _ -> []

-- | Return addresses of map_unbind (0x71f0a8, 0x71f164, 0x71f204, 0x71f3dc) and tag_release
-- (0x71f094, 0x71f150, 0x71f1f0, 0x71f3e4), which the owned image declares without a result,
-- whose stock caller writes r0 before reading it on every path.
resultUnread :: [Word32]
resultUnread = [0x71f0a8, 0x71f164, 0x71f204, 0x71f3dc, 0x71f094, 0x71f150, 0x71f1f0, 0x71f3e4]

-- | Register arguments of each owned entry, as its Rust signature declares them.
arity :: String -> Int
arity name = case name of
  "read" -> 4
  "write" -> 4
  "close" -> 4
  "open" -> 4
  "open_async" -> 3
  "open_wait" -> 2
  "open_unflagged" -> 3
  "open_unflagged_wait" -> 2
  "read_async" -> 4
  "read_wait" -> 3
  "write_async" -> 4
  "write_wait" -> 3
  "close_async" -> 4
  "close_wait" -> 3
  "translate" -> 2
  "media_ready" -> 1
  "map_bind" -> 1
  "map_unbind" -> 1
  "map_lookup" -> 1
  "tag_release" -> 1
  "post" -> 1
  "route" -> 1
  "intercept" -> 2
  _ -> 0

registersOf :: [T.Text] -> Value -> Value
registersOf names hit = object [K.fromText r .= field r (field "registers" hit) | r <- names]

argumentRegisters :: [T.Text]
argumentRegisters = ["r0", "r1", "r2", "r3"]

taskOf :: Value -> Value
taskOf hit = object ["kernel" .= field "kernel" (field "task" hit), "task_id" .= field "task_id" (field "task" hit), "kind" .= field "kind" (field "task" hit)]

readsOf :: Value -> Value
readsOf hit = A.toJSON [field "bytes" r | r <- arrayOf (field "reads" (field "observation" hit))]

-- * Request bytes the stock posters leave undefined

-- | Mediamsg's receive buffer: the request header, then the payload copied behind it.
receiveHeader, receivePayload :: Word32
receiveHeader = 0x91021c
receivePayload = 0x910228

payloadCapacity :: Int
payloadCapacity = 0x50

-- | The defined flags of a payload behind a 12-byte request header.
requestDefined :: [Word8] -> [Word8] -> [Bool]
requestDefined header = payloadDefined (littleEndian (take 2 header)) (fromIntegral (min (littleEndian (take 4 (drop 4 header))) (fromIntegral payloadCapacity)))

-- | The receive buffer's defined flags, from the header and payload bytes it holds.
receiveDefined :: [Word8] -> [Word8] -> [Bool]
receiveDefined header payload
  | littleEndian (take 4 (drop 8 header)) == receivePayload = requestDefined header payload
  | otherwise = map (const True) payload

-- | A state snapshot (result slot, then session and open set) with the receive buffer's
-- undefined payload bytes as "--".
maskState :: Value -> Value
maskState (Array snapshots) | [slot, String session] <- V.toList snapshots = A.toJSON [slot, String (maskSession (hexBytes session))]
maskState other = other

maskSession :: [Word8] -> T.Text
maskSession bytes = maskedHex flags bytes
  where
    Span (Address sessionStart) _ = sessionAndOpenSet
    headerAt = fromIntegral (receiveHeader - sessionStart)
    payloadAt = fromIntegral (receivePayload - sessionStart)
    payload = take payloadCapacity (drop payloadAt bytes)
    flags = replicate payloadAt True ++ receiveDefined (take 12 (drop headerAt bytes)) payload ++ repeat True

-- | A request header read and its payload read, with undefined payload bytes as "--".
requestReads :: Value -> Value
requestReads hit = case [field "bytes" r | r <- arrayOf (field "reads" (field "observation" hit))] of
  [String header, String payload] ->
    let bytes = hexBytes payload
     in A.toJSON [String header, String (maskedHex (requestDefined (hexBytes header) bytes) bytes)]
  other -> A.toJSON other

-- | The watched writes with each undefined receive-buffer payload byte, written or overwritten,
-- as null. Records without a value (model bulk writes) pass unchanged. A write covering the
-- header's code starts a request; a request's bytes are judged on the buffer its last write
-- leaves.
maskWrites :: [Value] -> [Value]
maskWrites records = concat (zipWith3 maskRequest requests (const True : judged) judged)
  where
    writes = [fromMaybe (0, 0, [], [], record) (parseWrite record) | record <- records]
    starts (address, size, _, _, _) = address <= receiveHeader && receiveHeader < address + fromIntegral size
    requests = case splitRequests writes of
      first : rest | not (any starts (take 1 first)) -> first : rest
      groups -> [] : groups
    images = drop 1 (scanl (foldl' apply) M.empty requests)
    judged = zipWith (\index image -> if index == (0 :: Int) then const True else definedIn image) [0 ..] images
    splitRequests [] = []
    splitRequests (w : ws) = let (same, next) = break starts ws in (w : same) : splitRequests next
    apply image (address, _, value, before, _) =
      let at bytes = M.fromList (zip [address ..] bytes)
       in M.union (at value) (M.union image (at before))
    definedIn image =
      let byteAt a = M.findWithDefault 0 a image
          payloadAddresses = take payloadCapacity [receivePayload ..]
          flags = M.fromList (zip payloadAddresses (receiveDefined (map byteAt (take 12 [receiveHeader ..])) (map byteAt payloadAddresses)))
       in \a -> M.findWithDefault True a flags
    maskRequest group previous current = zipWith mask group (scanl (\seen (address, _, value, _, _) -> foldr (:) seen (take (length value) [address ..])) [] group)
      where
        mask (address, _, value, before, record) seen
          | null value = record
          | otherwise =
              let addresses = [address ..]
                  keep defined b = if defined then Just b else Nothing
                  beforeDefined a = if a `elem` seen then current a else previous a
               in Object (KM.insert "value" (A.toJSON (zipWith keep (map current addresses) value)) (KM.insert "before" (A.toJSON (zipWith keep (map beforeDefined addresses) before)) (objectFields record)))
    objectFields (Object fields) = fields
    objectFields _ = KM.empty

-- | A CPU write as address, size, value bytes, overwritten bytes and the record.
parseWrite :: Value -> Maybe (Word32, Int, [Word8], [Word8], Value)
parseWrite record = do
  address <- hexValue (field "address" record)
  Number size <- Just (field "size" record)
  Number value <- Just (field "value" record)
  let count = truncate size :: Int
      word = truncate value :: Integer
      before = [fromIntegral (truncate b :: Integer) | Number b <- arrayOf (field "before" record)]
  pure (address, count, [fromIntegral (word `shiftR` (8 * i)) | i <- [0 .. count - 1]], before, record)

hexBytes :: T.Text -> [Word8]
hexBytes text = go (T.unpack text)
  where
    go (a : b : rest) | [(v, "")] <- readHex [a, b] = fromIntegral (v :: Int) : go rest
    go _ = []

maskedHex :: [Bool] -> [Word8] -> T.Text
maskedHex flags bytes = T.pack (concat (zipWith byte flags bytes))
  where
    byte True b = (if b < 16 then "0" else "") ++ showHex b ""
    byte False _ = "--"

littleEndian :: [Word8] -> Word32
littleEndian = foldr (\b acc -> acc `shiftL` 8 .|. fromIntegral b) 0

event :: Span -> Value -> Maybe Event
event body hit = do
  label <- textOf (field "site" hit)
  address <- hexValue (field "address" hit)
  lr <- hexValue (field "lr" hit)
  let common = ["core" .= field "core" hit, "task" .= taskOf hit, "state" .= maskState (field "memory" hit)]
  case label of
    _ | "fs:" `isPrefixOf` label ->
          let name = drop 3 label
              (live, dead) = splitAt (arity name) argumentRegisters
              captured = if name == "post" then requestReads hit else readsOf hit
           in Just (Event "entry" name (external body lr) (object (["kind" .= ("entry" :: T.Text), "name" .= name, "lr" .= hexWord lr, "arguments" .= registersOf live hit, "reads" .= captured] ++ common)) (registersOf dead hit))
      | "worker:" `isPrefixOf` label ->
          Just (Event "worker" label True (object (["kind" .= ("worker" :: T.Text), "name" .= label, "arguments" .= registersOf argumentRegisters hit, "reads" .= requestReads hit] ++ common)) (object []))
      | "backend:" `isPrefixOf` label, Just backend <- M.lookup address backendSites, not (external body lr) ->
          let arguments = if backendName backend == "fill_memory" && destinationOnStack hit then filter (/= "r0") (backendArguments backend) else backendArguments backend
           in Just (Event "backend" (backendName backend) True (object (["kind" .= ("backend" :: T.Text), "name" .= backendName backend, "arguments" .= registersOf arguments hit, "reads" .= backendReadsOf backend hit] ++ common)) (object []))
      | "backend:" `isPrefixOf` label -> Nothing
      | "divide-call:" `isPrefixOf` label ->
          Just (Event "backend" "divide" True (object (["kind" .= ("backend" :: T.Text), "name" .= ("divide" :: T.Text), "arguments" .= registersOf ["r0", "r1"] hit, "reads" .= ([] :: [Value])] ++ common)) (object []))
      | "divide-return:" `isPrefixOf` label ->
          Just (Event "backend-return" "divide" True (object (["kind" .= ("backend-return" :: T.Text), "name" .= ("divide" :: T.Text), "result" .= registersOf ["r0"] hit] ++ common)) (object []))
      | label == "call-return" -> do
          site <- hexValue (field "site" (field "observation" hit))
          case M.lookup site backendSites of
            Just backend
              | external body address -> Nothing
              | otherwise ->
                  let result = if backendName backend `elem` stackResults || (backendName backend == "fill_memory" && destinationOnStack hit) then [] else ["r0"]
                   in Just (Event "backend-return" (backendName backend) True (object (["kind" .= ("backend-return" :: T.Text), "name" .= backendName backend, "result" .= registersOf result hit] ++ common)) (object []))
            Nothing -> returned site
      | otherwise -> Nothing
  where
    returned site = do
          address <- hexValue (field "address" hit)
          let common = ["core" .= field "core" hit, "task" .= taskOf hit, "state" .= maskState (field "memory" hit)]
              name = fromMaybe (hexWord site) (M.lookup site entryNames)
              kind = if M.member site entryNames then "return" else "worker-return"
              unread r = r `elem` clobbered name || (r == "r0" && address `elem` resultUnread)
              dead = if kind == "return" then filter unread argumentRegisters else argumentRegisters
              live = filter (`notElem` dead) argumentRegisters
          Just (Event kind name (kind == "worker-return" || external body address) (object (["kind" .= kind, "name" .= name, "result" .= registersOf live hit, "reads" .= readsOf hit] ++ common)) (registersOf dead hit))

backendSites :: M.Map Word32 Backend
backendSites = M.fromList backends

-- | The backends whose r0 on return is the caller's stack argument advanced past the bytes they
-- wrote: local_record's through 0x722054 and volume_geometry's r1 + 0x40 through 0x70e6c4.
stackResults :: [String]
stackResults = ["local_record", "volume_geometry"]

-- | Whether r0 lies in the 3072 bytes above sp, the media task's stack size (id4.dis:265833): a
-- fill_memory destination there is in the caller's frame, whose address differs between roles.
destinationOnStack :: Value -> Bool
destinationOnStack hit = case (hexValue (field "r0" (field "registers" hit)), hexValue (field "sp" hit)) of
  (Just r0, Just sp) -> r0 >= sp && r0 - sp <= mediaTaskStack
  _ -> False

mediaTaskStack :: Word32
mediaTaskStack = 3072

-- | A backend call's captured bytes; a path read stops at its terminator, the bytes past it
-- being whatever the poster's frame held. entry_update and entry_update_one read the first 11
-- bytes of the name at r1 (0x70e8d8 with r2 = 11; entry_update_one also r1 + 4..8).
backendReadsOf :: Backend -> Value -> Value
backendReadsOf backend hit
  | backendName backend `elem` ["fs_open", "register_written", "parse_path", "directory_number", "fs_close_named", "fs_close_entry"] =
      A.toJSON [String (maskedHex (terminated bytes) bytes) | String text <- captured, let bytes = hexBytes text]
  | backendName backend `elem` ["entry_update", "entry_update_one"], String name : rest <- captured =
      A.toJSON (String (maskedHex (map (< (11 :: Int)) [0 ..]) (hexBytes name)) : rest)
  | otherwise = readsOf hit
  where
    captured = [field "bytes" r | r <- arrayOf (field "reads" (field "observation" hit))]
    terminated bytes = scanl (\open b -> open && b /= 0) True (take (length bytes - 1) bytes)

-- | The hits that are events, decoded one line at a time; the others are dropped as read. The
-- returns the bridge records for the divide call and return sites are the enclosing function's,
-- so they are dropped too.
loadEvents :: Span -> FilePath -> IO [Event]
loadEvents body directory = do
  bytes <- BL.readFile (directory </> "hits.jsonl")
  reverse . snd <$> foldM keep (S.empty, []) (filter (not . BL.null) (BLC.lines bytes))
  where
    keep (divideSites, kept) line = case A.eitherDecode line of
      Left problem -> ioError (userError problem)
      Right hit
        | Just label <- textOf (field "site" hit), any (`isPrefixOf` label) ["divide-call:", "divide-return:"], Just address <- hexValue (field "address" hit) ->
            retain (S.insert address divideSites) kept (event body hit)
        | textOf (field "site" hit) == Just "call-return", Just site <- hexValue (field "site" (field "observation" hit)), S.member site divideSites ->
            pure (divideSites, kept)
        | otherwise -> retain divideSites kept (event body hit)
    retain divideSites kept Nothing = pure (divideSites, kept)
    retain divideSites kept (Just e) =
      rnf (eventValue e) `seq` rnf (eventDead e) `seq` rnf (eventKind e, eventName e, eventExternal e) `seq` pure (divideSites, e : kept)

loadJson :: FilePath -> IO Value
loadJson path = B.readFile path >>= either (ioError . userError) pure . A.eitherDecodeStrict'

firstDifferences :: Int -> [Value] -> [Value] -> Value
firstDifferences limit stock owned =
  object
    [ "stock_length" .= length stock, "owned_length" .= length owned
    , "equal" .= (stock == owned)
    , "differences" .= take limit [object ["index" .= i, "stock" .= s, "owned" .= o] | (i, s, o) <- zip3 [0 :: Int ..] (pad stock) (pad owned), s /= o]
    ]
  where
    total = max (length stock) (length owned)
    pad xs = take total (xs ++ repeat Null)

counts :: [Event] -> M.Map String (Int, Int)
counts events = M.fromListWith add [(eventName e, if eventExternal e then (1, 0) else (0, 1)) | e <- events, eventKind e `elem` ["entry", "worker", "backend"]]
  where add (a, b) (c, d) = (a + c, b + d)

compareMain :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
compareMain stockDir ownedDir symbols output = do
  exists <- doesPathExist output
  need (not exists) "comparison output must be new"
  body <- readBody symbols
  let load directory = do
        events <- loadEvents body directory
        receipt <- loadJson (directory </> "receipt.json")
        steps <- arrayOf <$> loadJson (directory </> "steps.json")
        pure (events, receipt, steps)
  (stockEvents, stockReceipt, stockSteps) <- load stockDir
  (ownedEvents, ownedReceipt, ownedSteps) <- load ownedDir
  forM_ [stockReceipt, ownedReceipt] $ \r -> need (field "status" (field "outcome" r) == String "completed") "an observation did not complete"
  need (field "role" stockReceipt == String (roleName Stock)) "the first observation must have the stock role"
  let watches receipt steps = [field "watch" s | s <- arrayOf (field "reset_segments" receipt)] ++ [field "watch" s | s <- steps]
      writesOf receipt steps = maskWrites (concatMap (arrayOf . field "writes") (watches receipt steps))
      stockWrites = writesOf stockReceipt stockSteps
      ownedWrites = writesOf ownedReceipt ownedSteps
      interface events = [eventValue e | e <- events, eventExternal e]
      dead events = [eventDead e | e <- events, eventExternal e]
      internal events = [eventValue e | e <- events, not (eventExternal e)]
      fetchTotal receipt steps = sum [n | w <- watches receipt steps, Number c <- [field "fetch_count" w], let n = truncate c :: Integer]
      violations receipt steps = [v | w <- watches receipt steps, let v = field "violation" w, v /= Null]
      screens receipt steps = field "sha256" (field "attached_screen" receipt) : [field "sha256" (field "screen" s) | s <- steps]
      countTable = object [K.fromString name .= object ["stock" .= pairValue (M.lookup name stockCounts), "owned" .= pairValue (M.lookup name ownedCounts)] | name <- M.keys (M.union stockCounts ownedCounts)]
      pairValue = maybe (object ["interface" .= (0 :: Int), "internal" .= (0 :: Int)]) (\(a, b) -> object ["interface" .= a, "internal" .= b])
      stockCounts = counts stockEvents
      ownedCounts = counts ownedEvents
      interfaceCounts = M.filter (> 0) . M.map fst
      sequenceDiff = firstDifferences 20 (interface stockEvents) (interface ownedEvents)
      writeDiff = firstDifferences 20 stockWrites ownedWrites
      screenDiff = firstDifferences 20 (screens stockReceipt stockSteps) (screens ownedReceipt ownedSteps)
      ownedFetches = fetchTotal ownedReceipt ownedSteps
      card steps =
        [ object ["accepted_writes" .= field "accepted_writes" media, "accepted_write_bytes" .= field "accepted_write_bytes" media, "dirty_sectors" .= field "dirty_sectors" media]
        | s <- steps, idled <- take 1 (reverse (arrayOf (field "idle" s))), let media = field "media" idled
        ]
      finalHistory steps = [field "history" (field "media" idled) | s <- take 1 (reverse steps), idled <- take 1 (reverse (arrayOf (field "idle" s)))]
      cardOf steps = card steps ++ finalHistory steps
      cardDiff = firstDifferences 20 (cardOf stockSteps) (cardOf ownedSteps)
      behaviorEqual =
        interface stockEvents == interface ownedEvents
          && interfaceCounts stockCounts == interfaceCounts ownedCounts
          && stockWrites == ownedWrites
          && screens stockReceipt stockSteps == screens ownedReceipt ownedSteps
          && cardOf stockSteps == cardOf ownedSteps
          && null (violations stockReceipt stockSteps) && null (violations ownedReceipt ownedSteps)
          && sharedInputs stockReceipt == sharedInputs ownedReceipt
          && all (isJust . bridgeBinary) [stockReceipt, ownedReceipt]
      ownedRole = field "role" ownedReceipt == String (roleName Owned)
      equal = behaviorEqual && (not ownedRole || ownedFetches == 0)
      -- The launcher path differs between a named bridge and the composed session; the bridge reports the binary it runs.
      bridgeBinary receipt = textOf (field "emulator_binary" (field "inputs" (field "emulator_start" receipt)))
      sharedInputs receipt = case field "inputs" receipt of
        Object fields -> Object (KM.insert "bridge_binary" (A.toJSON (bridgeBinary receipt))
          (foldr KM.delete fields ["update", "body", "bridge", "composed-elf", "composed-publications", "trace-sites"]))
        other -> other
  BL.writeFile output $ A.encode $ object
    [ "schema" .= (1 :: Int)
    , "owned_body" .= spanValue body
    , "stock" .= object ["directory" .= stockDir, "inputs" .= field "inputs" stockReceipt, "hits" .= field "hit_count" stockReceipt, "events" .= length stockEvents, "interface_events" .= length (interface stockEvents), "internal_events" .= length (internal stockEvents), "retired_fetches" .= fetchTotal stockReceipt stockSteps, "watched_writes" .= length stockWrites]
    , "owned" .= object ["directory" .= ownedDir, "inputs" .= field "inputs" ownedReceipt, "hits" .= field "hit_count" ownedReceipt, "events" .= length ownedEvents, "interface_events" .= length (interface ownedEvents), "internal_events" .= length (internal ownedEvents), "retired_fetches" .= ownedFetches, "watched_writes" .= length ownedWrites]
    , "entry_counts" .= countTable
    , "interface_sequence" .= sequenceDiff
    , "dead_registers" .= firstDifferences 20 (dead stockEvents) (dead ownedEvents)
    , "watched_writes" .= writeDiff
    , "screens" .= object ["stock" .= screens stockReceipt stockSteps, "owned" .= screens ownedReceipt ownedSteps, "comparison" .= screenDiff]
    , "card" .= object ["stock" .= card stockSteps, "owned" .= card ownedSteps, "comparison" .= cardDiff]
    , "owned_retired_fetches_by_extent" .= [field "fetches_by_extent" w | w <- watches ownedReceipt ownedSteps]
    , "stock_retired_fetches_by_extent" .= [field "fetches_by_extent" w | w <- watches stockReceipt stockSteps]
    , "watch_violations" .= object ["stock" .= violations stockReceipt stockSteps, "owned" .= violations ownedReceipt ownedSteps]
    , "shared_inputs_equal" .= (sharedInputs stockReceipt == sharedInputs ownedReceipt)
    , "behavior_equal" .= behaviorEqual
    , "verdict" .= (if equal then "equal" else "different" :: T.Text)
    ]
  putStrLn ("verdict " ++ (if equal then "equal" else "different"))
  unless equal exitFailure
