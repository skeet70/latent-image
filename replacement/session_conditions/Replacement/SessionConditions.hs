{-# LANGUAGE OverloadedStrings #-}

-- | Session-1 conditions read on the day: the stock pre-read's settings windows, decoded with the
-- mapping table `conditions.json`. A row is confirmed only by a stock menu frame showing the value
-- beside the byte read in the same boot (its `source`); `bytes` holds the code facts. Each setting is a bit field of the stock profile image (two
-- images at `imagesBase + imagesStride * n`); the selector word picks the active one as
-- `ui_profile_setting_read` does (0x6439e0: image 0 when the word equals `selectorImage0`, else
-- image 1).
module Replacement.SessionConditions
  ( Table (..)
  , Setting (..)
  , ValueName (..)
  , Window (..)
  , Pass (..)
  , ReadFault (..)
  , Profile (..)
  , SettingRow (..)
  , LensCommunication (..)
  , Outcome (..)
  , Refusal (..)
  , readTable
  , planWindows
  , planJson
  , windowsJson
  , captureName
  , loadPasses
  , decodePass
  , refusals
  , overrideCells
  , overrideArmed
  , operationLogCells
  , OperationLogItem
  , OperationLogPath (..)
  , OperationLogFault (..)
  , parseOperationLogItem
  , operationLogItemByte
  , operationLogClosed
  , operationLogOpens
  , operationLogUnnamedBits
  , lensComCells
  , lensAbsentBaseline
  , startupModeCells
  , updateScreen
  , bootEndReminder
  ) where

import Data.Aeson (FromJSON (..), Value, object, withObject, (.:), (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (bit, complement, shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (intercalate)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes)
import Data.Word (Word32, Word8)
import Numeric (readHex, showHex)
import System.Directory (doesDirectoryExist, doesFileExist, listDirectory)
import System.FilePath ((</>))

data ValueName = ValueName {valueNumber :: Int, valueName :: String, valueState :: String} deriving (Eq, Show)

data Setting = Setting
  { settingId :: Int
  , settingName :: String
  , settingByte :: Int
  , settingShift :: Int
  , settingWidth :: Int
  , settingValues :: [ValueName]
  , settingRequired :: String
  , settingConfirmed :: Bool
  , settingBytes :: String
  , settingSource :: String
  } deriving (Eq, Show)

data Table = Table
  { selectorAddress :: Word32
  , selectorImage0 :: Word32
  , imagesBase :: Word32
  , imagesStride :: Word32
  , tableSettings :: [Setting]
  } deriving (Eq, Show)

newtype Hex = Hex {unHex :: Word32}

instance FromJSON Hex where
  parseJSON value = do
    text <- parseJSON value
    case text of
      '0' : 'x' : digits | [(n, "")] <- readHex digits, n <= toInteger (maxBound :: Word32) -> pure (Hex (fromInteger n))
      _ -> fail ("not a 0x hex word: " ++ text)

instance FromJSON ValueName where
  parseJSON = withObject "value" $ \o -> ValueName <$> o .: "value" <*> o .: "name" <*> o .: "state"

instance FromJSON Setting where
  parseJSON = withObject "setting" $ \o -> do
    ident <- unHex <$> o .: "id"
    byte <- unHex <$> o .: "byte"
    mapping <- o .: "mapping"
    confirmed <- case mapping :: String of
      "confirmed" -> pure True
      "pending" -> pure False
      _ -> fail ("mapping is confirmed or pending, not " ++ mapping)
    Setting (fromIntegral ident) <$> o .: "name" <*> pure (fromIntegral byte) <*> o .: "shift" <*> o .: "width"
      <*> o .: "values" <*> o .: "required" <*> pure confirmed <*> o .: "bytes" <*> o .: "source"

instance FromJSON Table where
  parseJSON = withObject "table" $ \o -> do
    selector <- o .: "selector"
    images <- o .: "images"
    Table <$> (unHex <$> selector .: "address") <*> (unHex <$> selector .: "image0_when")
      <*> (unHex <$> images .: "base") <*> (unHex <$> images .: "stride") <*> o .: "settings"

readTable :: FilePath -> IO Table
readTable path = do
  table <- either (fail . ((path ++ ": ") ++)) pure . Aeson.eitherDecodeStrict =<< B.readFile path
  either (fail . ((path ++ ": ") ++)) pure (validate table)

validate :: Table -> Either String Table
validate table
  | null settings = Left "no settings"
  | otherwise = mapM_ check settings >> pure table
  where
    settings = tableSettings table
    check s
      | settingWidth s < 1 || settingShift s < 0 || settingShift s + settingWidth s > 8 = Left (settingName s ++ ": field outside its byte")
      | settingRequired s `notElem` ["on", "off"] = Left (settingName s ++ ": required is on or off")
      | any ((`notElem` ["on", "off"]) . valueState) (settingValues s) = Left (settingName s ++ ": a value state is not on or off")
      | otherwise = Right ()

-- | One read-ram window: the selector word, then each image's span over every setting's byte.
data Window = Window {windowAddress :: Word32, windowLength :: Int, windowPurpose :: String} deriving (Eq, Show)

span' :: Table -> (Int, Int)
span' table = (minimum bytes, maximum bytes) where bytes = map settingByte (tableSettings table)

planWindows :: Table -> [Window]
planWindows table =
  Window (selectorAddress table) 4 "profile image selector (0x6439e0: image 0 when it holds 3, else image 1)"
    : [ Window (imageAddress table n + fromIntegral low) (high - low + 1)
          ("profile image " ++ show n ++ " bytes 0x" ++ showHex low "" ++ "..0x" ++ showHex high "" ++ ": " ++ names)
      | n <- [0, 1 :: Int] ]
    ++ [ Window address bytes purpose | (address, bytes, purpose) <- overrideCells ++ operationLogCells ++ lensComCells ++ startupModeCells ]
  where
    (low, high) = span' table
    names = intercalate "; " [settingName s ++ " (0x" ++ showHex (settingId s) "" ++ ")" | s <- tableSettings table]

-- | The cells FUN_00d0bf78 (x70view c44204c8c1 `app/ui/machines/tu_00d0b9d0.c:206`, exact) reads to
-- arm the auto-power-off timer: with byte 0x96b465 == 1 it arms nothing; otherwise, when word
-- 0x956b8c == 1 and word 0x9500ec == 3, it arms the 30 s delay (byte 0x96b4f6 s) whatever AUTO
-- POWER OFF holds (C1Writers writers.md, AUTO POWER OFF).
overrideCells :: [(Word32, Int, String)]
overrideCells =
  [ (0x00956b8c, 4, "auto-power-off override: ui_input_settings +0x354 (armed at 1)")
  , (0x009500ec, 4, "UI startup mode: frame_policy +0xbb6c (8 = firmware-update screen; auto-power-off override armed at 3)")
  , (0x0096b465, 1, "auto-power-off skip: xm1_ui_delay_state +0x65 (no timer at 1)")
  ]

-- | The cells of stock's operation-log gate 0xed45f8, which tests a bit of configuration item
-- 0x266, the byte at [*0x96ca50 + 0x266], by event class.
operationLogCells :: [(Word32, Int, String)]
operationLogCells =
  [ (0x0096ca50, 4, "operation log: configuration base pointer (expected 0x41acd800)")
  , (operationLogDump, operationLogDumpBytes, "operation log: configuration bytes 0x264..0x267 (byte 2 = item 0x266, required 0x00)")
  , (0x4167780c, 4, "operation log: latch (0 = not yet written this boot)")
  ]

configurationBase, operationLogDump :: Word32
configurationBase = 0x41acd800
operationLogDump = configurationBase + 0x264

operationLogDumpBytes :: Int
operationLogDumpBytes = 4

-- | Configuration item 0x266, from a complete read at the expected base.
newtype OperationLogItem = OperationLogItem Word8 deriving (Eq, Show)

-- | The stock log paths the item's named bits open.
data OperationLogPath
  = FaultAndErrorEvent  -- ^ bit 0: event classes 1-4 and 0xc0
  | SwitchOff  -- ^ bit 2: event class 6
  | KeyCombination  -- ^ bit 3: event class 7
  deriving (Eq, Show, Enum, Bounded)

pathBit :: OperationLogPath -> Int
pathBit path = case path of
  FaultAndErrorEvent -> 0
  SwitchOff -> 2
  KeyCombination -> 3

data OperationLogFault
  = ItemUnread
  | BaseMoved Word32  -- ^ the configuration base the camera holds
  deriving (Eq, Show)

-- | The item from the base-pointer window and the 0x41acda64 dump.
parseOperationLogItem :: Maybe B.ByteString -> Maybe B.ByteString -> Either OperationLogFault OperationLogItem
parseOperationLogItem baseWindow dumpWindow = case (littleEndian <$> baseWindow, dumpWindow) of
  (Just base, _) | base /= configurationBase -> Left (BaseMoved base)
  (Just _, Just dump) | B.length dump == operationLogDumpBytes -> Right (OperationLogItem (B.index dump 2))
  _ -> Left ItemUnread

operationLogItemByte :: OperationLogItem -> Word8
operationLogItemByte (OperationLogItem byte) = byte

-- | Whether the item admits a session: every bit clear, named or not.
operationLogClosed :: OperationLogItem -> Bool
operationLogClosed (OperationLogItem byte) = byte == 0

operationLogOpens :: OperationLogItem -> [OperationLogPath]
operationLogOpens (OperationLogItem byte) = filter (testBit byte . pathBit) [minBound .. maxBound]

-- | The set bits no known path tests.
operationLogUnnamedBits :: OperationLogItem -> Word8
operationLogUnnamedBits (OperationLogItem byte) = byte .&. complement (foldr ((.|.) . bit . pathBit) 0 [minBound .. maxBound])

littleEndian :: B.ByteString -> Word32
littleEndian = B.foldr (\byte rest -> rest `shiftL` 8 .|. fromIntegral byte) 0

-- | Lens communication (queue 98; x70view c44204c8c1 tu_006b7a8c.c, bytes): its state and three previous states, its
-- last message header and its link transfer queue. State 1 answers locally; state 2, the open link, is entered only
-- from state 1 by a received 0x7200.
lensComCells :: [(Word32, Int, String)]
lensComCells =
  [ (0x00973760, 16, "lens communication state and previous states (1 local answers, 2 link open; machine 0x6b9b8c)")
  , (0x0091a548, 4, "lens communication last message header: opcode halfword, sender byte, queue byte (diagnostic)")
  , (0x009738b8, 12, "lens link transfer queue: head, tail, count (filled only in state 2)")
  ]

data LensCommunication = LensCommunication
  { lensState :: Word32
  , lensPrevious :: [Word32]
  , lensQueue :: [Word32]  -- ^ head, tail, count
  } deriving (Eq, Show)

-- | State 1, no recorded state 2, and an empty transfer queue.
lensAbsentBaseline :: LensCommunication -> Bool
lensAbsentBaseline lens = lensState lens == 1 && 2 `notElem` lensPrevious lens && all (== 0) (lensQueue lens)

-- | The UI's pending startup mode; the mode itself is the second override cell. The power-on classifier
-- `ui_frame_set_bf10` (exact C, x70view c44204c8c1 `ui_record_state_bodies_2_exact3.c`) sets mode 8, the
-- firmware-update screen, only with input 9 held at power-on.
startupModeCells :: [(Word32, Int, String)]
startupModeCells = [(0x009500f8, 4, "UI pending startup mode: frame_policy +0xbb78 (8 = firmware-update screen)")]

-- | Whether the startup mode or the pending one reads 8.
updateScreen :: Outcome -> Bool
updateScreen outcome = Just 8 `elem` [outcomeStartupMode outcome, outcomeStartupPending outcome]

imageAddress :: Table -> Int -> Word32
imageAddress table n = imagesBase table + imagesStride table * fromIntegral n

planJson :: Table -> BL.ByteString
planJson = windowsJson . planWindows

-- | A read-ram plan of these windows.
windowsJson :: [Window] -> BL.ByteString
windowsJson windows = Aeson.encode (object ["windows" .= zipWith window [0 :: Int ..] windows])
  where
    window index w = object ["index" .= index, "address" .= hex8 (windowAddress w), "length" .= windowLength w, "purpose" .= windowPurpose w] :: Value

hex8 :: Word32 -> String
hex8 w = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex w ""

-- | `transport/FujiAF/ReadRam.hs` `ramCaptureName`: ram/PPP-AAAAAAAA.bin.
captureName :: Int -> Word32 -> FilePath
captureName pass address = "ram" </> (replicate (3 - length digits) '0' ++ digits ++ "-" ++ drop 2 (hex8 address) ++ ".bin")
  where digits = show pass

-- | One pass's captures by address, at whatever length they were read.
newtype Pass = Pass (M.Map Word32 B.ByteString)

data ReadFault = ReadMissing | ReadLength Int deriving (Eq, Show)

-- | Every pass in a read-ram output directory, holding the plan windows that were captured.
loadPasses :: Table -> FilePath -> IO [(Int, Pass)]
loadPasses table dir = do
  present <- doesDirectoryExist (dir </> "ram")
  if not present then fail (dir ++ ": no ram/ captures") else pure ()
  files <- listDirectory (dir </> "ram")
  let passNumbers = M.keys (M.fromList [(n, ()) | file <- files, Just n <- [passOf file]])
  if null passNumbers then fail (dir ++ ": no ram/ captures") else pure ()
  mapM (\n -> (,) n . Pass . M.fromList . catMaybes <$> mapM (load n . windowAddress) (planWindows table)) passNumbers
  where
    passOf file = case break (== '-') file of
      (digits, '-' : _) | length digits == 3, all (`elem` ['0' .. '9']) digits -> Just (read digits)
      _ -> Nothing
    load n address = do
      let path = dir </> captureName n address
      captured <- doesFileExist path
      if captured then Just . (,) address <$> B.readFile path else pure Nothing

data SettingRow = SettingRow
  { rowSetting :: Setting
  , rowByte :: Word8
  , rowValue :: Int
  , rowOther :: Int  -- ^ the other image's value
  , rowName :: Either String ValueName
  , rowMet :: Bool
  } deriving (Show)

data Profile = Profile {profileSelector :: Word32, profileImage :: Int, profileRows :: [SettingRow]} deriving (Show)

-- | A pass decoded. A value whose windows were not read whole is absent, and `outcomeReadFaults` names them.
data Outcome = Outcome
  { outcomeReadFaults :: [(Window, ReadFault)]
  , outcomeProfile :: Maybe Profile
  , outcomeOverride :: Maybe (Word32, Word32, Word32)  -- ^ the three override cells, in `overrideCells` order
  , outcomeOperationLog :: Either OperationLogFault OperationLogItem
  , outcomeOperationLogLatch :: Maybe Word32
  , outcomeLens :: Maybe LensCommunication
  , outcomeLensHeader :: Maybe Word32
  , outcomeStartupMode :: Maybe Word32
  , outcomeStartupPending :: Maybe Word32
  } deriving (Show)

-- | A reason the SD boot must not follow this pre-read.
data Refusal
  = RefusedRead Window ReadFault
  | RefusedSetting Setting
  | RefusedOperationLog
  | RefusedLens
  | RefusedUpdateScreen
  deriving (Eq, Show)

refusals :: Outcome -> [Refusal]
refusals outcome =
  [RefusedRead window fault | (window, fault) <- outcomeReadFaults outcome]
    ++ [RefusedSetting (rowSetting row) | Just profile <- [outcomeProfile outcome], row <- profileRows profile, not (rowMet row)]
    ++ [RefusedOperationLog | logRefused]
    ++ [RefusedLens | Just lens <- [outcomeLens outcome], not (lensAbsentBaseline lens)]
    ++ [RefusedUpdateScreen | updateScreen outcome]
  where
    logRefused = case outcomeOperationLog outcome of
      Right item -> not (operationLogClosed item)
      Left (BaseMoved _) -> True
      Left ItemUnread -> False

-- | Whether FUN_00d0bf78 would arm its 30 s auto-power-off delay regardless of the setting.
overrideArmed :: (Word32, Word32, Word32) -> Bool
overrideArmed (input, mode, skip) = input == 1 && mode == 3 && skip /= 1

decodePass :: Table -> Pass -> Outcome
decodePass table (Pass captures) = Outcome
  { outcomeReadFaults = [(window, fault) | window <- windows, Just fault <- [faultOf window]]
  , outcomeProfile = profile <$> cell (selectorAddress table) <*> image 0 <*> image 1
  , outcomeOverride = (,,) <$> cell 0x00956b8c <*> cell 0x009500ec <*> cell 0x0096b465
  , outcomeOperationLog = parseOperationLogItem (whole 0x0096ca50) (whole operationLogDump)
  , outcomeOperationLogLatch = cell 0x4167780c
  , outcomeLens = lens =<< ((,) <$> whole 0x00973760 <*> whole 0x009738b8)
  , outcomeLensHeader = cell 0x0091a548
  , outcomeStartupMode = cell 0x009500ec
  , outcomeStartupPending = cell 0x009500f8
  }
  where
    windows = planWindows table
    complete = M.fromList
      [(windowAddress w, bytes) | w <- windows, Just bytes <- [M.lookup (windowAddress w) captures], B.length bytes == windowLength w]
    faultOf w = case M.lookup (windowAddress w) captures of
      Nothing -> Just ReadMissing
      Just bytes | B.length bytes /= windowLength w -> Just (ReadLength (B.length bytes))
      _ -> Nothing
    whole address = M.lookup address complete
    cell address = littleEndian <$> whole address
    wordsOf bytes = [littleEndian (B.take 4 (B.drop at bytes)) | at <- [0, 4 .. B.length bytes - 4]]
    lens (states, queue) = case wordsOf states of
      state : previous -> Just (LensCommunication state previous (wordsOf queue))
      [] -> Nothing
    (low, _) = span' table
    image n = whole (imageAddress table n + fromIntegral low)
    profile selector image0 image1 =
      let active = if selector == selectorImage0 table then 0 else 1
          (current, other) = if active == 0 then (image0, image1) else (image1, image0)
      in Profile selector active (map (row current other) (tableSettings table))
    row current other s =
      let byteIn bytes = B.index bytes (settingByte s - low)
          field b = (fromIntegral b `shiftR` settingShift s) .&. ((1 `shiftL` settingWidth s) - 1)
          value = field (byteIn current)
          named = case [v | v <- settingValues s, valueNumber v == value] of
            v : _ -> Right v
            [] -> Left "value outside the mapping"
          ok = settingConfirmed s && either (const False) ((== settingRequired s) . valueState) named
      in SettingRow s (byteIn current) value (field (byteIn other)) named ok

-- | The verification boot must not commit settings or change the header used to start the SD boot.
bootEndReminder :: String
bootEndReminder = "End this read-only stock boot by removing the battery at the idle shooting screen. Do not use the power switch."
