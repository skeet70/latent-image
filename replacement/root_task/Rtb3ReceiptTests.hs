module Main (main) where

import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.Rtb3Receipt

putWords :: [Word32] -> B.ByteString
putWords = B.concat . map U.putWord32

challengeBytes :: B.ByteString
challengeBytes = putWords [1, 2, 3, 4]

header :: Word32 -> Word32 -> Word32 -> B.ByteString
header published completed = headerWithState published completed 0 0 0

headerWithState :: Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> B.ByteString
headerWithState published completed lost entryTick latestTick progress = putWords
  [ 0x33425452, 3, 128, 48, 128, 6272, 0, 104, 0x11223344, 0x400c0800, 0xfff91000, 100
  , 1, 2, 3, 4, 0x00ad0000, 1, 124, 0xe36b3e05, published, completed, lost, 0, 0, 0
  , entryTick, latestTick, 0, 0, 0, progress
  ]

firstRow :: Word32 -> B.ByteString
firstRow = clockRow 0 0 0xd22a637d

clockRow :: Word32 -> Word32 -> Word32 -> Word32 -> B.ByteString
clockRow before after intentSeal final = putWords
  [0x00010101, 0, 0, 0, 0, before, intentSeal, 0, 0, after, 0, final]
  <> B.replicate (6144 - 48) 0

assert :: Bool -> String -> IO ()
assert True _ = pure ()
assert False reason = fail reason

main :: IO ()
main = do
  let started = header 0 0 0x98481e45
      entered = header 1 0 0xb1972c9a
      returned = header 1 1 0x8a1eeb23
      emptyRows = B.replicate 6144 0
      intentRows = firstRow 0
      returnedRows = firstRow 0x1e797dd8
      parse h rowsLow rowsHigh tailHeader = decode 0x11223344 challengeBytes h rowsLow rowsHigh tailHeader
  assert (case parse started emptyRows emptyRows started of Right receipt -> null (rows receipt); _ -> False)
    "zero-operation entry header is valid"
  assert (case parse entered intentRows intentRows entered of
      Right receipt -> case rows receipt of [Row { outcome = IntentOnly }] -> intents receipt == 1 && results receipt == 0; _ -> False
      _ -> False) "published intent has no invented result"
  assert (case parse returned returnedRows returnedRows returned of
      Right receipt -> case rows receipt of
        [Row { outcome = VoidHandback, beforeTick = 0, afterTick = Just 0 }] -> results receipt == 1
        _ -> False
      _ -> False) "architect golden vector accepts a zero-tick void handback"
  assert (case parse returned returnedRows intentRows returned of Left Unpaired -> True; _ -> False)
    "different aliases refuse the reply"
  assert (case parse entered intentRows intentRows returned of Left Unpaired -> True; _ -> False)
    "return during the read refuses nonmatching bookends"
  assert (case parse entered returnedRows returnedRows entered of Left Torn -> True; _ -> False)
    "reply bytes preceding the committed result seal do not count as handback"
  let wrappedIntent = headerWithState 1 0 0 0xfffffffe 0xffffffff 0xeeb97d0f
      wrappedResult = headerWithState 1 1 0 0xfffffffe 1 0xa5b4d5cc
      wrappedRow = clockRow 0xffffffff 0 0xacd59af0 0
      wrappedReply = clockRow 0xffffffff 1 0xacd59af0 0x124890c1
  assert (case parse wrappedIntent wrappedRow wrappedRow wrappedIntent of
      Right receipt -> case rows receipt of
        [row] -> beforeTick row == 0xffffffff && afterTick row == Nothing && latestTick receipt == 0xffffffff
        _ -> False
      _ -> False) "a wrapping intent remains open without an inferred timeout"
  assert (case parse wrappedResult wrappedReply wrappedReply wrappedResult of
      Right receipt -> case rows receipt of
        [row] -> beforeTick row == 0xffffffff && afterTick row == Just 1 && latestTick receipt == 1
        _ -> False
      _ -> False) "a wrapping handback retains both raw ticks"
  let lostHeader = headerWithState 1 1 1 0 0 0xe8d62a30
  assert (case parse lostHeader returnedRows returnedRows lostHeader of Left Lost -> True; _ -> False)
    "a sealed loss counter refuses apparently complete rows"
  assert (case parse returned (B.take 6143 returnedRows) returnedRows returned of Left WrongExtent -> True; _ -> False)
    "truncated rows refuse before word access"
  assert (case decode 0x11223345 challengeBytes returned returnedRows returnedRows returned of Left WrongBuild -> True; _ -> False)
    "wrong image build refuses"
  assert (case decode 0x11223344 (B.replicate 16 0) returned returnedRows returnedRows returned of
      Left WrongChallenge -> True; _ -> False) "stale challenge refuses"
  assert (case parse returned intentRows intentRows returned of Left Torn -> True; _ -> False)
    "result published without its row seal is torn"
  let wrongOrdinal = U.putWord32 0x00010102 <> B.drop 4 returnedRows
  assert (case parse returned wrongOrdinal wrongOrdinal returned of Left WrongGrammar -> True; _ -> False)
    "reordered operation refuses even with a valid header"
  let dirtyTail = B.take 48 returnedRows <> U.putWord32 1 <> B.drop 52 returnedRows
  assert (case parse returned dirtyTail dirtyTail returned of Left WrongTail -> True; _ -> False)
    "future rows may not carry data"
  let plan = readWindows
  assert (length plan == 54 && all ((<= 240) . windowLength) plan
    && take 1 plan == [Window 0x40ad0000 128 HighHeaderFirst]
    && plan !! 26 == Window 0x00ad17f0 144 LowRows
    && plan !! 52 == Window 0x40ad17f0 144 HighRows
    && last plan == Window 0x00ad0000 128 LowHeaderLast)
    "both aliases use 26 bounded row chunks between the header bookends"
