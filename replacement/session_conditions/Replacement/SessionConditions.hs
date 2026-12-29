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
  , Outcome (..)
  , readTable
  , planWindows
  , planJson
  , captureName
  , loadPasses
  , decodePass
  , passMet
  , overrideCells
  , overrideArmed
  , operationLogCells
  , OperationLogItem
  , OperationLogPath (..)
  , OperationLogReadFault (..)
  , parseOperationLogItem
  , operationLogItemByte
  , operationLogClosed
  , operationLogOpens
  , operationLogUnnamedBits
  , bootEndReminder
  ) where

import Data.Aeson (FromJSON (..), Value, object, withObject, (.:), (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (bit, complement, shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (intercalate, sort)
import qualified Data.Map.Strict as M
import Data.Word (Word32, Word8)
import Numeric (readHex, showHex)
import System.Directory (doesDirectoryExist, listDirectory)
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
    ++ [ Window address bytes purpose | (address, bytes, purpose) <- overrideCells ++ operationLogCells ]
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
  , (0x009500ec, 4, "auto-power-off override: frame_policy +0xbb6c (armed at 3)")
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

data OperationLogReadFault
  = ReadMissing
  | ReadLength Word32 Int  -- ^ window address, bytes read
  | BaseMoved Word32  -- ^ the configuration base the camera holds
  deriving (Eq, Show)

-- | The item from the base-pointer window and the 0x41acda64 dump.
parseOperationLogItem :: B.ByteString -> B.ByteString -> Either OperationLogReadFault OperationLogItem
parseOperationLogItem base dump
  | B.length base /= 4 = Left (ReadLength 0x0096ca50 (B.length base))
  | littleEndian base /= configurationBase = Left (BaseMoved (littleEndian base))
  | B.length dump /= operationLogDumpBytes = Left (ReadLength operationLogDump (B.length dump))
  | otherwise = Right (OperationLogItem (B.index dump 2))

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

imageAddress :: Table -> Int -> Word32
imageAddress table n = imagesBase table + imagesStride table * fromIntegral n

planJson :: Table -> BL.ByteString
planJson table = Aeson.encode (object ["windows" .= zipWith window [0 :: Int ..] (planWindows table)])
  where
    window index w = object ["index" .= index, "address" .= hex8 (windowAddress w), "length" .= windowLength w, "purpose" .= windowPurpose w] :: Value

hex8 :: Word32 -> String
hex8 w = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex w ""

-- | `transport/FujiAF/ReadRam.hs` `ramCaptureName`: ram/PPP-AAAAAAAA.bin.
captureName :: Int -> Word32 -> FilePath
captureName pass address = "ram" </> (replicate (3 - length digits) '0' ++ digits ++ "-" ++ drop 2 (hex8 address) ++ ".bin")
  where digits = show pass

-- | One pass's windows, in `planWindows` order.
newtype Pass = Pass [B.ByteString]

-- | Every pass in a read-ram output directory: each holds all plan windows at their lengths.
loadPasses :: Table -> FilePath -> IO [(Int, Pass)]
loadPasses table dir = do
  present <- doesDirectoryExist (dir </> "ram")
  if not present then fail (dir ++ ": no ram/ captures") else pure ()
  files <- listDirectory (dir </> "ram")
  let passNumbers = sort (M.keys (M.fromList [(n, ()) | file <- files, Just n <- [passOf file]]))
  if null passNumbers then fail (dir ++ ": no ram/ captures") else pure ()
  mapM (\n -> (,) n . Pass <$> mapM (load n) (planWindows table)) passNumbers
  where
    passOf file = case break (== '-') file of
      (digits, '-' : _) | length digits == 3, all (`elem` ['0' .. '9']) digits -> Just (read digits)
      _ -> Nothing
    load n w = do
      let path = dir </> captureName n (windowAddress w)
      bytes <- B.readFile path
      if B.length bytes == windowLength w then pure bytes else fail (path ++ ": " ++ show (B.length bytes) ++ " bytes, plan says " ++ show (windowLength w))

data Outcome = Outcome
  { outcomeSelector :: Word32
  , outcomeImage :: Int
  , outcomeRows :: [(Setting, Word8, Int, Int, Either String ValueName, Bool)]
    -- ^ setting, active byte, active value, other image's value, its name, whether it is as required
  , outcomeOverride :: (Word32, Word32, Word32)  -- ^ the three override cells, in `overrideCells` order
  , outcomeOperationLog :: Either OperationLogReadFault OperationLogItem
  , outcomeOperationLogLatch :: Maybe Word32
  } deriving (Show)

-- | Whether FUN_00d0bf78 would arm its 30 s auto-power-off delay regardless of the setting.
overrideArmed :: Outcome -> Bool
overrideArmed outcome = case outcomeOverride outcome of
  (input, mode, skip) -> input == 1 && mode == 3 && skip /= 1

decodePass :: Table -> Pass -> Outcome
decodePass table (Pass windows) = Outcome selector active (map row (tableSettings table)) override operationLog latch
  where
    (selectorBytes, images, cells) = case windows of
      s : i0 : i1 : rest -> (s, [i0, i1], rest)
      _ -> (B.empty, [], [])
    selector = littleEndian selectorBytes
    override = case cells of
      input : mode : skip : _ -> (littleEndian input, littleEndian mode, littleEndian skip)
      _ -> (0, 0, 0)
    (operationLog, latch) = case drop 3 cells of
      base : dump : latchBytes : _ -> (parseOperationLogItem base dump, Just (littleEndian latchBytes))
      _ -> (Left ReadMissing, Nothing)
    active = if selector == selectorImage0 table then 0 else 1
    (low, _) = span' table
    byteIn n s = B.index (images !! n) (settingByte s - low)
    field s b = (fromIntegral b `shiftR` settingShift s) .&. ((1 `shiftL` settingWidth s) - 1)
    row s =
      let b = byteIn active s
          value = field s b
          named = case [v | v <- settingValues s, valueNumber v == value] of
            v : _ -> Right v
            [] -> Left "value outside the mapping"
          ok = settingConfirmed s && either (const False) ((== settingRequired s) . valueState) named
      in (s, b, value, field s (byteIn (1 - active) s), named, ok)

-- | Every setting as required and the operation log closed.
passMet :: Outcome -> Bool
passMet outcome = all (\(_, _, _, _, _, ok) -> ok) (outcomeRows outcome) && either (const False) operationLogClosed (outcomeOperationLog outcome)

-- | How the stock pre-read boot must end. A battery pull during stock's power-off write leaves a
-- block the C1 map build repairs with an erase and programs the lock refuses, which ends the
-- session at the first read (C1Writers writers.md, boot repair).
bootEndReminder :: String
bootEndReminder =
  "End this stock boot by removing the battery at the idle shooting screen, or by a power-off that has fully completed; \
  \never pull the battery while the camera is powering off (a cut power-off write leaves a block C1 cannot repair, \
  \and the session would end at the first read)."
