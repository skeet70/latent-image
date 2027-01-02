module Main (main) where

import qualified Data.ByteString as B
import Data.Bits ((.&.), (.|.), shiftL, shiftR)
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.RootTask.Rtb3Receipt as V3
import Replacement.RootTask.Rtb4Receipt
import qualified Replacement.RootTask.RtbWire as Wire

putWords :: [Word32] -> B.ByteString
putWords = B.concat . map U.putWord32

challengeBytes :: B.ByteString
challengeBytes = putWords [1, 2, 3, 4]

assert :: Bool -> String -> IO ()
assert True _ = pure ()
assert False reason = fail reason

replace :: Int -> Word32 -> [Word32] -> [Word32]
replace offset value values = take offset values ++ [value] ++ drop (offset + 1) values

immutable :: [Word32]
immutable =
  [ 0x34425452, 4, 128, 48, 128, 6272, 0, 104, 0x11223344, 0x400c0800, 0, 100
  , 1, 2, 3, 4, 0x00ad0000, 2, 124
  ]

headerSeal :: Word32
headerSeal = Wire.highSeal (Wire.seal 0x811c9dc5 (0x48 : immutable))

headerWith :: Int -> Int -> Word32 -> Word32 -> Word32 -> Word32 -> B.ByteString
headerWith published completed stop lost entryTick latestTick = putWords
  (fields ++ [Wire.highSeal (Wire.seal headerSeal (0x50 : drop 20 fields))])
  where
    fields = immutable ++
      [headerSeal, fromIntegral published, fromIntegral completed, lost, 0, 0, stop
      , entryTick, latestTick, 0, 0, 0]

siteArgs :: Int -> (Word32, [Word32], Word32, Word32, Word32)
siteArgs ordinal
  | ordinal == 1 = (1, [], 1, 0, 0)
  | ordinal == 2 = (2, [], 1, 0, 0)
  | ordinal == 3 = (3, [0x01010000], 1, 0, 0)
  | ordinal == 4 = (4, [0x72835c], 1, 0, 0)
  | ordinal >= 5 && ordinal <= 101 = (5, [fromIntegral (ordinal - 4), 1], 2, 0xfffffffb, 0)
  | ordinal >= 102 && ordinal <= 109 =
      let code = fromIntegral (ordinal - 96)
      in (code, if code == 11 then [1] else [], if code == 12 || code == 13 then 2 else 1, 0, 0)
  | ordinal >= 110 && ordinal <= 116 =
      let code = fromIntegral (ordinal - 96)
      in (code, case code of 17 -> [0x726478]; 19 -> [34, 0, 0]; _ -> [],
          if code == 20 then 2 else 1, if code == 20 then 2 else 0, 0)
  | ordinal == 117 = (25, [], 1, 0, 0)
  | ordinal == 118 = (26, [30, 0, 0x69cc18, 0x96ca4c], 3, 0, 30001)
  | ordinal == 119 = (3, [0x11010000], 1, 0, 0)
  | otherwise = (27, [0], 2, 0, 0)

rowWords :: Int -> Bool -> [Word32]
rowWords ordinal complete =
  [packed, args !! 0, args !! 1, args !! 2, args !! 3, 0, intentSeal]
    ++ (if complete then [raw, out, 0, 0, resultSeal] else replicate 5 0)
  where
    (code, arguments, kind, raw, out) = siteArgs ordinal
    args = take 4 (arguments ++ repeat 0)
    packed = fromIntegral ordinal .|. (code `shiftL` 8) .|. (1 `shiftL` 16)
      .|. (fromIntegral (length arguments) `shiftL` 24)
    intentSeal = Wire.highSeal (Wire.seal headerSeal (0x49 : [packed] ++ args ++ [0]))
    resultSeal = (kind `shiftL` 28)
      .|. (Wire.seal headerSeal (0x52 : kind : [packed] ++ args ++ [0, intentSeal, raw, out, 0, 0]) .&. 0x0fffffff)

reseal :: [Word32] -> [Word32]
reseal values = replace 11 resultSeal (replace 6 intentSeal values)
  where
    intentSeal = Wire.highSeal (Wire.seal headerSeal (0x49 : take 6 values))
    kind = (values !! 11) `shiftR` 28
    resultSeal = (kind `shiftL` 28)
      .|. (Wire.seal headerSeal (0x52 : kind : take 11 (replace 6 intentSeal values)) .&. 0x0fffffff)

receiptRows :: Int -> Int -> [(Int, [Word32])] -> B.ByteString
receiptRows published completed overrides =
  putWords (concat [maybe (rowWords ordinal (ordinal <= completed)) id (lookup ordinal overrides)
                   | ordinal <- [1 .. published]])
    <> B.replicate (6144 - 48 * published) 0

parse :: Int -> Int -> Word32 -> [(Int, [Word32])] -> Either Refusal Receipt
parse published completed stop overrides =
  decode 0x11223344 challengeBytes header rows rows header
  where
    header = headerWith published completed stop 0 0 0
    rows = receiptRows published completed overrides

refuses :: Refusal -> Either Refusal Receipt -> Bool
refuses expected result = case result of Left actual -> expected == actual; _ -> False

main :: IO ()
main = do
  assert (headerSeal == 0xd2bbec15) "RTB4 immutable header seal matches the frozen vector"
  let initial = rowWords 3 True
      later = rowWords 119 True
  assert (initial !! 0 == 0x01010303 && initial !! 1 == 0x01010000
    && initial !! 6 == 0xd2eba11f && initial !! 11 == 0x1b6c5718
    && later !! 0 == 0x01010377 && later !! 1 == 0x11010000
    && later !! 6 == 0xe175428b && later !! 11 == 0x1121def8)
    "both retained marker seals match the frozen independent row vectors"
  assert (case parse 3 2 0 [] of
      Right receipt -> case drop 2 (rows receipt) of
        [Row { outcome = IntentOnly, afterTick = Nothing }] -> stop receipt == Running
        _ -> False
      _ -> False) "initial marker intent does not claim stock entry or effect"
  assert (case parse 119 118 0 [] of
      Right receipt -> case drop 118 (rows receipt) of
        [Row { outcome = IntentOnly, afterTick = Nothing }] -> stop receipt == Running
        _ -> False
      _ -> False) "later marker intent may remain open after registration"
  assert (case parse 120 119 4 [] of
      Right receipt -> case (drop 2 (rows receipt), drop 118 (rows receipt)) of
        (Row { outcome = VoidHandback } : _, [Row { outcome = VoidHandback }, Row { outcome = IntentOnly }]) ->
          intents receipt == 120 && results receipt == 119 && stop receipt == CleanupIntent
        _ -> False
      _ -> False) "normal cleanup intent retains both stock marker handbacks"
  let registration = rowWords 118 True
      registrationStatus value = reseal (replace 7 value registration)
      registrationToken value = reseal (replace 8 value registration)
      normal = either (const False) normalCleanup
  assert (normal (parse 120 119 4 [])) "cleanup intent with successful registration is normal"
  assert (normal (parse 120 119 4 [(118, registrationToken 39999)])) "last stock token is valid"
  assert (not (normal (parse 120 120 5 []))) "cleanup return remains diagnostic"
  assert (not (normal (parse 120 119 4 [(118, registrationStatus 0xfffffffb)])))
    "a stock token without successful registration is not a normal receipt"
  assert (not (normal (parse 120 119 4 [(118, registrationToken 40000)])))
    "a token outside the stock range is not a normal receipt"
  let oldOp = reseal (replace 0 0x01020303 initial)
      kind4 = reseal (replace 11 0x40000000 (replace 8 0x40802024 initial))
      kind5 = reseal (replace 11 0x50000000 (replace 10 0 initial))
      kind6 = reseal (replace 11 0x60000000 (replace 10 0x1540 initial))
      rawMarker = reseal (replace 7 12345 initial)
      slotMarker = reseal (replace 8 0x40802024 initial)
      countMarker = reseal (replace 10 30001 initial)
      wrongArg = reseal (replace 1 0x11010000 initial)
      wrongOrdinal = reseal (replace 0 0x01010304 initial)
  mapM_ (\(name, badRow) -> assert (refuses WrongGrammar (parse 3 3 0 [(3, badRow)])) name)
    [ ("resealed v3 marker operation is not retained", oldOp)
    , ("resealed marker write outcome is not v4 handback", kind4)
    , ("resealed marker disabled outcome is not v4 handback", kind5)
    , ("resealed marker full outcome is not v4 handback", kind6)
    , ("marker raw result refuses", rawMarker)
    , ("marker slot refuses", slotMarker)
    , ("marker timer payload refuses", countMarker)
    , ("wrong marker operation refuses", wrongArg)
    , ("reordered marker row refuses", wrongOrdinal)
    ]
  let laterWrong = reseal (replace 1 0x01010000 later)
  assert (refuses WrongGrammar (parse 119 119 0 [(119, laterWrong)]))
    "later marker must carry its distinct operation"
  let header = headerWith 3 3 0 0 0 0
      bytes = receiptRows 3 3 []
      wrongHeader = U.putWord32 0x33425452 <> B.drop 4 header
      staleVersion = B.take 4 header <> U.putWord32 3 <> B.drop 8 header
      unpaired = B.take 96 bytes <> U.putWord32 1 <> B.drop 100 bytes
      dirtyTail = B.take 144 bytes <> U.putWord32 1 <> B.drop 148 bytes
  assert (refuses WrongHeader (decode 0x11223344 challengeBytes wrongHeader bytes bytes wrongHeader))
    "v3 magic refuses regardless of seal"
  assert (refuses WrongHeader (decode 0x11223344 challengeBytes staleVersion bytes bytes staleVersion))
    "mixed v3 version refuses"
  assert (refuses WrongChallenge (decode 0x11223344 (B.replicate 16 0) header bytes bytes header))
    "a stale session challenge refuses"
  assert (refuses WrongBuild (decode 0x11223345 challengeBytes header bytes bytes header))
    "a different staged build refuses"
  assert (refuses Unpaired (decode 0x11223344 challengeBytes header bytes unpaired header))
    "mismatched low and high aliases refuse"
  assert (refuses WrongTail (decode 0x11223344 challengeBytes header dirtyTail dirtyTail header))
    "unpublished tail bytes refuse"
  assert (refuses Unpaired (decode 0x11223344 challengeBytes header bytes bytes (headerWith 3 2 0 0 0 0)))
    "header bookends must match"
  assert (refuses WrongStop (parse 120 120 4 []))
    "cleanup return cannot masquerade as cleanup intent"
  let windows = readWindows
  assert (length windows == 54 && all ((<= 240) . windowLength) windows
    && sum (map windowLength windows) + sum [32, 16, 120, 52, 8, 8, 4] == 12784
    && readPlanValue == V3.readPlanValue)
    "both versions share the same exact sixty-one-window bounded plan"
