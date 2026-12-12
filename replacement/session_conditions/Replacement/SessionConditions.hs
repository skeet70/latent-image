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
  , faultLogCells
  , faultLogEnabled
  , lensComCells
  , lensLinkOpen
  , startupModeCells
  , updateScreen
  , bootEndReminder
  ) where

import Data.Aeson (FromJSON (..), Value, object, withObject, (.:), (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (shiftL, shiftR, (.&.))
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
    ++ [ Window address bytes purpose | (address, bytes, purpose) <- overrideCells ++ faultLogCells ++ lensComCells ++ startupModeCells ]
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

-- | The cells deciding whether stock's fault log writer 0xed468c writes the operation log to NAND
-- (through 0x6fb7c8, the lock's site 0x0389) on a type 1-4 fault, prefetch and data aborts
-- included (TerminalEvents, run 20261210T041818Z-te-c1-cfg266).
-- - 0xed45f8(type) returns bit 0 of configuration item 0x266, which `read_cfgdata_byte` 0x69f8fc
--   reads at [*0x96ca50 + 0x266].
-- - The writer runs only while latch word 0x4167780c reads 0, and sets it to 1 just before writing.
-- The item's window assumes the base pointer 0x41acd800 that every v3 run reads; another base
-- needs a re-read at the new base + 0x264.
faultLogCells :: [(Word32, Int, String)]
faultLogCells =
  [ (0x0096ca50, 4, "operation log on fault: configuration base pointer (expected 0x41acd800)")
  , (faultLogBase + 0x264, 4, "operation log on fault: configuration bytes 0x264..0x267 (byte 2 = item 0x266, bit 0 = log on type 1-4 faults)")
  , (0x4167780c, 4, "operation log on fault: latch (0 = not yet written this boot)")
  ]

faultLogBase :: Word32
faultLogBase = 0x41acd800

-- | Lens communication (queue 98; x70view c44204c8c1 tu_006b7a8c.c, bytes): its state and
-- previous states (1 local answers, 2 link open, entered only from state 1 by a received 0x7200),
-- its last message header and its link transfer queue, read as C1's plan reads them.
lensComCells :: [(Word32, Int, String)]
lensComCells =
  [ (0x00973760, 16, "lens communication state and previous states (1 local answers, 2 link open; machine 0x6b9b8c)")
  , (0x0091a548, 4, "lens communication last message header: opcode halfword, sender byte, queue byte")
  , (0x009738b8, 12, "lens link transfer queue: head, tail, count (filled only in state 2)")
  ]

-- | Whether lens communication's state or a previous state reads 2 (the link was open).
lensLinkOpen :: Outcome -> Bool
lensLinkOpen outcome = let (states, _, _) = outcomeLensCom outcome in 2 `elem` states

-- | The UI's pending startup mode, frame_policy +0xbb78 (the mode itself, +0xbb6c, is the second
-- override cell). The power-on classifier `ui_frame_set_bf10` (exact C, x70view c44204c8c1
-- `ui_record_state_bodies_2_exact3.c`) sets mode 8, the firmware-update screen and the only way to
-- UI machine 46's 0x7200 producer, only with input 9 held at power-on.
startupModeCells :: [(Word32, Int, String)]
startupModeCells = [(0x009500f8, 4, "UI pending startup mode: frame_policy +0xbb78 (8 = firmware-update screen)")]

-- | Whether the startup mode or the pending one reads 8: the firmware-update screen, a stop.
updateScreen :: Outcome -> Bool
updateScreen outcome = let (_, mode, _) = outcomeOverride outcome in mode == 8 || outcomeStartupPending outcome == 8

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
  , outcomeFaultLog :: (Word32, Word32, Word32)  -- ^ base pointer, bytes 0x264..0x267, latch (`faultLogCells`)
  , outcomeLensCom :: ([Word32], Word32, [Word32])  -- ^ state words, last message header, transfer queue (`lensComCells`)
  , outcomeStartupPending :: Word32  -- ^ the pending startup mode (`startupModeCells`)
  } deriving (Show)

-- | Whether FUN_00d0bf78 would arm its 30 s auto-power-off delay regardless of the setting.
overrideArmed :: Outcome -> Bool
overrideArmed outcome = case outcomeOverride outcome of
  (input, mode, skip) -> input == 1 && mode == 3 && skip /= 1

-- | Whether the fault log writer would write on a type 1-4 fault: item 0x266 bit 0 set and the
-- latch clear. `Left` names the base to re-read at when the pointer is not the expected one.
faultLogEnabled :: Outcome -> Either Word32 Bool
faultLogEnabled outcome = case outcomeFaultLog outcome of
  (base, bytes, latch)
    | base /= faultLogBase -> Left base
    | otherwise -> Right ((bytes `shiftR` 16) .&. 1 == 1 && latch == 0)

decodePass :: Table -> Pass -> Outcome
decodePass table (Pass windows) = Outcome selector active (map row (tableSettings table)) override faultLog lensCom pending
  where
    (selectorBytes, images, cells) = case windows of
      s : i0 : i1 : rest -> (s, [i0, i1], rest)
      _ -> (B.empty, [], [])
    word bytes = sum [fromIntegral (B.index bytes i) `shiftL` (8 * i) | i <- [0 .. B.length bytes - 1]] :: Word32
    selector = word selectorBytes
    override = case cells of
      input : mode : skip : _ -> (word input, word mode, word skip)
      _ -> (0, 0, 0)
    faultLog = case take 3 (drop 3 cells) of
      [base, bytes, latch] -> (word base, word bytes, word latch)
      _ -> (0, 0, 0)
    wordsOf bytes = [word (B.take 4 (B.drop (4 * i) bytes)) | i <- [0 .. B.length bytes `div` 4 - 1]]
    lensCom = case take 3 (drop 6 cells) of
      [states, header, transfer] -> (wordsOf states, word header, wordsOf transfer)
      _ -> ([], 0, [])
    pending = case drop 9 cells of
      [mode] -> word mode
      _ -> 0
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

passMet :: Outcome -> Bool
passMet = all (\(_, _, _, _, _, ok) -> ok) . outcomeRows

-- | How the stock pre-read boot must end. A battery pull during stock's power-off write leaves a
-- block the C1 map build repairs with an erase and programs the lock refuses, which ends the
-- session at the first read (C1Writers writers.md, boot repair).
bootEndReminder :: String
bootEndReminder =
  "End this stock boot by removing the battery at the idle shooting screen, or by a power-off that has fully completed; \
  \never pull the battery while the camera is powering off (a cut power-off write leaves a block C1 cannot repair, \
  \and the session would end at the first read)."
