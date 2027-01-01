{-# LANGUAGE OverloadedStrings #-}
module Replacement.RootTask.Rtb3Receipt
  ( Receipt(..), Row(..), Outcome(..), Stop(..), Refusal(..), Window(..), WindowRole(..)
  , receiptBytes, initialReceipt, readWindows, readPlanValue, decode, receiptValue
  ) where

import Control.Monad (unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits ((.&.), (.|.), shiftL, shiftR, xor)
import qualified Data.ByteString as B
import Data.Word (Word8, Word32)
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)

receiptBytes :: Int
receiptBytes = 6272

initialReceipt :: B.ByteString
initialReceipt = B.replicate receiptBytes 0

newtype Site = Site Word8 deriving (Eq, Show)
newtype Ordinal = Ordinal Word8 deriving (Eq, Show)

data Outcome = IntentOnly | VoidHandback | RawR0 Word32 | Registration Word32 Word32
  | MarkerWritten Word32 Word32 Word32 | MarkerDisabled Word32 | MarkerFull Word32
  deriving (Eq, Show)

data Row = Row
  { ordinal :: Ordinal
  , site :: Site
  , arguments :: [Word32]
  , beforeTick :: Word32
  , afterTick :: Maybe Word32
  , outcome :: Outcome
  } deriving (Eq, Show)

data Stop = Running | InitARefused | InitBRefused | AlternateHalt | CleanupIntent | CleanupReturned
  deriving (Eq, Show)

data Receipt = Receipt
  { buildId :: Word32
  , challenge :: B.ByteString
  , entryTick :: Word32
  , latestTick :: Word32
  , stop :: Stop
  , intents :: Int
  , results :: Int
  , rows :: [Row]
  } deriving (Eq, Show)

data Refusal = WrongExtent | Unpaired | WrongHeader | WrongBuild | WrongChallenge | WrongSeal
  | WrongGrammar | Torn | Lost | WrongTail | WrongStop deriving (Eq, Show)

data WindowRole = HighHeaderFirst | LowRows | HighRows | LowHeaderLast
  | BankIdentity | RootEntry | StockMarker | StockCallback | ChargerLeaf | FifoWriter | UsbClock
  deriving (Eq, Show)
data Window = Window { windowAddress :: Word32, windowLength :: Int, windowRole :: WindowRole }
  deriving (Eq, Show)

readWindows :: [Window]
readWindows = [Window 0x40ad0000 128 HighHeaderFirst]
  ++ chunks 0x00ad0080 LowRows
  ++ chunks 0x40ad0080 HighRows
  ++ [Window 0x00ad0000 128 LowHeaderLast]
  where
    chunks base role = [Window (base + fromIntegral (240 * index)) (if index == 25 then 144 else 240) role
                       | index <- [0 :: Int .. 25]]

readPlanValue :: Value
readPlanValue = object ["windows" .= zipWith planWindow [0 :: Int ..] windows]
  where
    windows = [Window 0x40aca400 32 BankIdentity, Window 0x00aca420 16 RootEntry
      , Window 0x0072872c 120 StockMarker, Window 0x0069cc18 52 StockCallback
      , Window 0x006b5b40 8 ChargerLeaf, Window 0x0064c5e0 8 FifoWriter]
      ++ readWindows ++ [Window 0x400c0800 4 UsbClock]
    planWindow index window = object
      [ "index" .= index
      , "address" .= ("0x" ++ pad (showHex (windowAddress window) ""))
      , "length" .= windowLength window
      , "purpose" .= show (windowRole window)
      ]
    pad digits = replicate (8 - length digits) '0' ++ digits

word :: B.ByteString -> Int -> Word32
word bytes index = U.word32At bytes (4 * index)

foldWord :: Word32 -> Word32 -> Word32
foldWord state value = (state `xor` value) * 0x01000193

seal :: Word32 -> [Word32] -> Word32
seal = foldl foldWord

highSeal :: Word32 -> Word32
highSeal value = value .|. 0x80000000

expectedSite :: Int -> [B.ByteString] -> Maybe Word8
expectedSite index entries
  | index >= 1 && index <= 4 = Just ([1, 2, 3, 4] !! (index - 1))
  | index >= 5 && index <= 101 = Just 5
  | index >= 102 && index <= 109 = Just ([6, 7, 8, 9, 10, 11, 12, 13] !! (index - 102))
  | index >= 110 && index <= 116 = Just ([14, 15, 16, 17, 18, 19, 20] !! (index - 110))
  | index == 117 = Just (if word (entries !! 115) 7 == 0 then 21 else 25)
  | index >= 118 && index <= 124 =
      if word (entries !! 115) 7 /= 0
        then at [26, 3, 27] (index - 118)
        else let writes = word (entries !! 116) 7 /= 0
             in if writes && index <= 121 then Just 19
                else at [22, 23, 24] (index - if writes then 122 else 118)
  | otherwise = Nothing
  where
    at values offset
      | offset >= 0 && offset < length values = Just (values !! offset)
      | otherwise = Nothing

expectedArguments :: Int -> Word8 -> [Word32]
expectedArguments index code = case code of
  3 -> [if index == 3 then 0x01010000 else 0x11010000]
  4 -> [0x72835c]
  5 -> [fromIntegral (index - 4), 1]
  11 -> [1]
  17 -> [0x726478]
  19 -> case index of
    115 -> [34, 0, 0]
    118 -> [34, 0, 0]
    119 -> [31, 60, 0]
    120 -> [32, 0, 0]
    121 -> [34, 1, 0]
    _ -> []
  21 -> [34]
  26 -> [30, 0, 0x69cc18, 0x96ca4c]
  27 -> [0]
  _ -> []

decode :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString
  -> Either Refusal Receipt
decode expectedBuild expectedChallenge highHeader lowRows highRows lowHeader = do
  unless (B.length highHeader == 128 && B.length lowHeader == 128
    && B.length lowRows == 6144 && B.length highRows == 6144
    && B.length expectedChallenge == 16) (Left WrongExtent)
  unless (highHeader == lowHeader && lowRows == highRows) (Left Unpaired)
  let h = word highHeader
      challengeBytes = B.take 16 (B.drop 48 highHeader)
      immutableSeal = highSeal (seal 0x811c9dc5 (0x48 : map h [0 .. 18]))
      progressSeal = highSeal (seal (h 19) (0x50 : map h [20 .. 30]))
      published = fromIntegral (h 20)
      completed = fromIntegral (h 21)
      entries = [B.take 48 (B.drop (48 * index) lowRows) | index <- [0 .. published - 1]]
  unless (h 0 == 0x33425452 && h 1 == 3 && h 2 == 128 && h 3 == 48
    && h 4 == 128 && h 5 == 6272 && h 6 == 0 && h 7 == 104
    && h 9 == 0x400c0800 && h 10 == 0xfff91000 && h 11 == 100
    && h 16 == 0x00ad0000 && h 17 == 1 && h 18 == 124
    && all ((== 0) . h) [28 .. 30]) (Left WrongHeader)
  unless (h 8 == expectedBuild) (Left WrongBuild)
  unless (challengeBytes == expectedChallenge && B.any (/= 0) challengeBytes) (Left WrongChallenge)
  unless (h 19 == immutableSeal && h 31 /= 0 && h 31 == progressSeal) (Left WrongSeal)
  unless (h 20 <= 124 && completed <= published && published <= completed + 1) (Left WrongGrammar)
  unless (h 22 == 0 && h 23 == 0 && h 24 == 0) (Left Lost)
  unless (B.all (== 0) (B.drop (48 * published) lowRows)) (Left WrongTail)
  parsed <- traverse (parseRow (h 19) completed entries) [1 .. published]
  finalStop <- case h 25 of
    0 -> Right Running
    1 -> Right InitARefused
    2 -> Right InitBRefused
    3 -> Right AlternateHalt
    4 -> Right CleanupIntent
    5 -> Right CleanupReturned
    _ -> Left WrongStop
  let lastEdge = case reverse parsed of
        [] -> h 26
        latest : _ -> maybe (beforeTick latest) id (afterTick latest)
  unless (h 27 == lastEdge && validStop finalStop published completed parsed) (Left WrongStop)
  pure Receipt { buildId = h 8, challenge = challengeBytes, entryTick = h 26
    , latestTick = h 27, stop = finalStop, intents = published, results = completed, rows = parsed }

parseRow :: Word32 -> Int -> [B.ByteString] -> Int -> Either Refusal Row
parseRow immutableSeal completed entries index = do
  let bytes = entries !! (index - 1)
      w = word bytes
      packed = w 0
      code = fromIntegral ((packed `shiftR` 8) .&. 0xff)
      op = (packed `shiftR` 16) .&. 0xff
      argc = fromIntegral (packed `shiftR` 24)
      expectedArgs = expectedArguments index code
      actual = map w [1 .. 4]
      intentSeal = highSeal (seal immutableSeal (0x49 : map w [0 .. 5]))
  unless ((packed .&. 0xff) == fromIntegral index
    && expectedSite index entries == Just code
    && op == (if code == 3 then 2 else 1)
    && argc == length expectedArgs && take argc actual == expectedArgs
    && all (== 0) (drop argc actual)) (Left WrongGrammar)
  unless (w 6 == intentSeal) (Left Torn)
  outcomeValue <- if index > completed
    then do
      unless (all ((== 0) . w) [7 .. 11]) (Left Torn)
      pure IntentOnly
    else do
      let kind = w 11 `shiftR` 28
          expected = (kind `shiftL` 28)
            .|. (seal immutableSeal (0x52 : kind : map w [0 .. 10]) .&. 0x0fffffff)
      unless (w 11 == expected) (Left Torn)
      case kind of
        1 | code `notElem` [3, 5, 12, 13, 20, 21, 26, 27]
              && all ((== 0) . w) [7, 8, 10] -> Right VoidHandback
        2 | code `elem` [5, 12, 13, 20, 21, 27] && w 8 == 0 && w 10 == 0 -> Right (RawR0 (w 7))
        3 | code == 26 && w 10 == 0 -> Right (Registration (w 7) (w 8))
        4 | code == 3 && w 8 /= 0 && w 8 .&. 3 == 0 -> Right (MarkerWritten (w 7) (w 8) (w 10))
        5 | code == 3 && w 7 == 0 && w 8 == 0 && w 10 /= 1 -> Right (MarkerDisabled (w 10))
        6 | code == 3 && w 7 == 0 && w 8 == 0 && w 10 >= 0x1540 -> Right (MarkerFull (w 10))
        _ -> Left WrongGrammar
  pure Row { ordinal = Ordinal (fromIntegral index), site = Site code, arguments = expectedArgs
    , beforeTick = w 5, afterTick = if index > completed then Nothing else Just (w 9)
    , outcome = outcomeValue }

validStop :: Stop -> Int -> Int -> [Row] -> Bool
validStop finalStop published completed parsed
  | any isRefusedInit (take (length parsed - 1) parsed) = False
  | otherwise = case (finalStop, reverse parsed) of
  (Running, []) -> True
  (Running, lastRow : _) -> site lastRow /= Site 27
    && not (site lastRow == Site 24 && outcome lastRow == VoidHandback)
    && not (isRefusedInit lastRow)
  (InitARefused, lastRow : _) -> completed == published && site lastRow == Site 12 && isRefused lastRow
  (InitBRefused, lastRow : _) -> completed == published && site lastRow == Site 13 && isRefused lastRow
  (AlternateHalt, lastRow : _) -> completed == published && published `elem` [120, 124]
    && site lastRow == Site 24 && outcome lastRow == VoidHandback
  (CleanupIntent, lastRow : _) -> published == 120 && completed == 119
    && site lastRow == Site 27 && outcome lastRow == IntentOnly
  (CleanupReturned, lastRow : _) -> published == 120 && completed == 120
    && site lastRow == Site 27 && case outcome lastRow of RawR0 _ -> True; _ -> False
  _ -> False
  where
    isRefusedInit row = site row `elem` [Site 12, Site 13] && isRefused row
    isRefused row = case outcome row of RawR0 raw -> raw /= 0; _ -> False

receiptValue :: Receipt -> Value
receiptValue receipt = object
  [ "schema" .= ("RTB3" :: String), "build_id" .= buildId receipt
  , "challenge_hex" .= concatMap byteHex (B.unpack (challenge receipt))
  , "clock" .= object ["source" .= ("core0-kernel-tick" :: String), "nominal_hz" .= (100 :: Int)
                      , "entry" .= entryTick receipt, "last_edge" .= latestTick receipt]
  , "intents" .= intents receipt, "results" .= results receipt
  , "stop" .= show (stop receipt), "next" .= ("NotReached" :: String)
  , "rows" .= map rowValue (rows receipt)
  ]
  where
    byteHex byte = let hex = "0123456789abcdef" in [hex !! fromIntegral (byte `div` 16), hex !! fromIntegral (byte `mod` 16)]
    rowValue row = object
      [ "ordinal" .= (case ordinal row of Ordinal value -> value)
      , "site" .= (case site row of Site value -> value)
      , "arguments" .= arguments row, "pre_tick" .= beforeTick row, "post_tick" .= afterTick row
      , "result" .= resultValue (site row) (outcome row)
      ]
    resultValue callSite outcomeValue = case outcomeValue of
      IntentOnly -> object ["state" .= ("IntentOnlyAtCut" :: String)]
      VoidHandback -> object ["state" .= ("Handback" :: String)]
      RawR0 raw -> object ["state" .= (if callSite `elem` [Site 12, Site 13] && raw /= 0
                                   then "Refused" else "Returned" :: String), "raw" .= raw]
      Registration raw token -> object ["state" .= (if raw == 0 then "Returned" else "Refused" :: String)
                                       , "raw" .= raw, "out" .= token, "async_completion" .= ("Unobserved" :: String)]
      MarkerWritten raw slot seenTick -> object ["state" .= ("MarkerWritten" :: String)
        , "timer_count_raw" .= raw, "slot" .= slot, "stored_tick" .= seenTick]
      MarkerDisabled enabled -> object ["state" .= ("MarkerDisabled" :: String), "enable" .= enabled]
      MarkerFull count -> object ["state" .= ("MarkerFull" :: String), "count" .= count]
