{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM_, unless)
import Data.Aeson (Value, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as Builder
import qualified Data.ByteString.Lazy as L
import Data.Word (Word32)
import Replacement.RootTask.Rtb4GuardReceipt

assert :: String -> Bool -> IO ()
assert label condition = unless condition (fail label)

wordsLE :: [Word32] -> B.ByteString
wordsLE = L.toStrict . Builder.toLazyByteString . foldMap Builder.word32LE

replaceAt :: Int -> a -> [a] -> [a]
replaceAt index value input = take index input ++ value : drop (index + 1) input

putWordAt :: Int -> Word32 -> B.ByteString -> B.ByteString
putWordAt offset value bytes = B.take offset bytes <> wordsLE [value] <> B.drop (offset + 4) bytes

snapshot :: [[Word32]] -> [[Word32]] -> [B.ByteString]
snapshot rows0 rows1 = [generation0, generation1] ++ pieces payload0 ++ pieces payload1 ++ [generation0, generation1]
  where
    lane rows = (generation, generation <> wordsLE [0] <> records <> B.replicate (496 - B.length records) 0)
      where
        generation = wordsLE [2 * fromIntegral (length rows)]
        records = wordsLE (concat rows)
    (generation0, payload0) = lane rows0
    (generation1, payload1) = lane rows1
    pieces bytes = [B.take 240 bytes, B.take 240 (B.drop 240 bytes), B.drop 480 bytes]

request, root, maskA, maskB, refusedBackup :: [Word32]
request = [0x384, 1, 0x07c00119, 0xffffff01, 0x11223344, 0x55667788, 0, 0]
root = [0x395, 2, 0xaca62c, 0x80000000, 0x22, 0, 0, 0]
maskA = [0x395, 2, 0x6a5b34, 0x80000000, 7, 0, 1, 0]
maskB = [0x395, 2, 0x69d0c0, 0x80000000, 7, 0, 1, 0]
refusedBackup = [0x395, 1, 0x06a500bc, 0, 0x40, 0xf1, 3, 0]

valid :: [B.ByteString]
valid = snapshot [request, root] [maskB, maskA]

reportRow :: Int -> Word32 -> String -> Word32 -> Word32 -> [Word32] -> Value
reportRow slot site disposition lr status args = object
  [ "slot" .= slot, "site" .= site, "disposition" .= disposition, "raw_caller_lr" .= lr
  , "raw_status" .= status, "arguments" .= args
  ]

report :: Word32 -> [Value] -> Word32 -> [Value] -> Value
report generation0 rows0 generation1 rows1 = object
  [ "schema" .= ("RTB4Guard" :: String), "guard_abi_revision" .= (1 :: Int)
  , "scope" .= ("SampledPoint" :: String), "cross_core_order" .= ("Unobserved" :: String)
  , "lanes" .= [lane 0 generation0 rows0, lane 1 generation1 rows1]
  ]
  where
    lane core generation rows = object ["core" .= (core :: Int), "generation" .= generation, "records" .= rows]

parsed :: [B.ByteString] -> Either Refusal Receipt
parsed bytes = samplesFromReads bytes >>= decode

assertReport :: String -> Value -> [B.ByteString] -> IO ()
assertReport label expected bytes = case parsed bytes of
  Right receipt -> assert label (receiptValue receipt == expected)
  Left reason -> fail (label ++ ": " ++ show reason)

assertRefused :: (String, Refusal, [B.ByteString]) -> IO ()
assertRefused (label, expected, bytes) = case parsed bytes of
  Left actual -> assert (label ++ ": " ++ show actual) (actual == expected)
  Right _ -> fail (label ++ ": decoded a refused snapshot")

main :: IO ()
main = do
  assert "uncached reads bracket both lane payloads" $ map window readWindows ==
    [ (0x40acf000, 4, Open Core0), (0x40acf200, 4, Open Core1)
    , (0x40acf008, 240, Payload Core0 FirstChunk), (0x40acf0f8, 240, Payload Core0 SecondChunk)
    , (0x40acf1e8, 24, Payload Core0 FinalChunk)
    , (0x40acf208, 240, Payload Core1 FirstChunk), (0x40acf2f8, 240, Payload Core1 SecondChunk)
    , (0x40acf3e8, 24, Payload Core1 FinalChunk)
    , (0x40acf004, 4, Close Core0), (0x40acf204, 4, Close Core1)
    ]
  let requestRow slot = reportRow slot 0x384 "Refused" 0x07c00119 0xffffff01 [0x11223344, 0x55667788, 0]
      rootRow slot = reportRow slot 0x395 "Forwarded" 0xaca62c 0x80000000 [0x22, 0, 0]
      maskARow slot = reportRow slot 0x395 "Forwarded" 0x6a5b34 0x80000000 [7, 0, 1]
      maskBRow slot = reportRow slot 0x395 "Forwarded" 0x69d0c0 0x80000000 [7, 0, 1]
      refusedRow slot = reportRow slot 0x395 "Refused" 0x06a500bc 0 [0x40, 0xf1, 3]
  assertReport "each lane preserves its own slots and raw status"
    (report 4 [requestRow 0, rootRow 1] 4 [maskBRow 0, maskARow 1]) valid
  assertReport "an empty lane is valid only as part of a complete snapshot"
    (report 0 [] 6 [maskARow 0, rootRow 1, maskBRow 2]) (snapshot [] [maskA, root, maskB])
  assertReport "full lane decodes records spanning both chunk boundaries"
    (report 30 (map requestRow [0 .. 6] ++ [refusedRow 7] ++ map requestRow [8 .. 13] ++ [maskARow 14])
      4 [rootRow 0, maskBRow 1])
    (snapshot (replicate 7 request ++ [refusedBackup] ++ replicate 6 request ++ [maskA]) [root, maskB])
  let normal = either (const False) normalBoot . parsed
  assert "normal guard receipt has three ordered core-0 admissions" (normal (snapshot [root, maskA, maskB] []))
  assert "reordered admissions are diagnostic only" (not (normal (snapshot [root, maskB, maskA] [])))
  assert "nonempty core 1 is diagnostic only" (not (normal (snapshot [root, maskA] [maskB])))
  assert "unexpected refusals are diagnostic only" (not (normal (snapshot [root, maskA, maskB, request] [])))
  let changed index offset value = replaceAt index (putWordAt offset value (valid !! index)) valid
      generation0 n = replaceAt 0 (wordsLE [n]) (replaceAt 8 (wordsLE [n]) (changed 2 0 n))
      otherBackup row = snapshot [request, root] [maskB, maskA, row]
      issuer = [0x390, 1, 0x6f0224, 11, 0x1234, 0x40, 0, 0]
      flaggedIssuer = let bytes = snapshot [issuer, root] [maskB, maskA]
                      in replaceAt 2 (putWordAt 4 2 (bytes !! 2)) bytes
      shutdown = [0x395, 2, 0x6a5c90, 0x80000000, 5, 0xf0, 0, 0]
      malformed0 label row = (label, MalformedRecord Core0 (Slot 0), snapshot [row, root] [maskB, maskA])
  forM_
    [ ("missing sample", WrongSampleCount, take 9 valid)
    , ("extra sample", WrongSampleCount, valid ++ [B.empty])
    , ("truncated final payload chunk", WrongExtent (Payload Core1 FinalChunk), replaceAt 7 (B.replicate 23 0) valid)
    , ("oversized closing sample", WrongExtent (Close Core1), replaceAt 9 (B.replicate 8 0) valid)
    , ("stale close after first commit edge", IncoherentGeneration Core0, changed 8 0 2)
    , ("stale open before second commit edge", IncoherentGeneration Core1, changed 1 0 2)
    , ("stale embedded generation with equal bookends", IncoherentGeneration Core0, changed 2 0 2)
    , ("odd generation in all three copies", OddGeneration Core0, generation0 5)
    , ("even generation beyond record capacity", Overflow Core0, generation0 32)
    , ("overflow flag on coherent generation", LaneFlags Core0 1, changed 2 4 1)
    , ("untrusted flag on coherent generation", LaneFlags Core0 2, flaggedIssuer)
    , ("unknown flag on coherent generation", LaneFlags Core0 4, changed 2 4 4)
    , ("issuer denied even with forged zero flags", UntrustedIssuer Core0 (Slot 0), snapshot [issuer, root] [maskB, maskA])
    , ("duplicate approval on different lanes", DuplicateApproval RootPostWrite, snapshot [request, root] [maskB, maskA, root])
    , ("missing boot approval", MissingApproval MaskedWrite6a5b34, snapshot [request, root] [maskB])
    , ("all-zero lanes do not prove a union verdict", MissingApproval RootPostWrite, snapshot [] [])
    , ("unknown approval by raw caller LR", UnknownApproval Core1 (Slot 2), otherBackup (replaceAt 2 0xaca628 root))
    , ("unknown approval by mode", UnknownApproval Core1 (Slot 2), otherBackup (replaceAt 6 1 root))
    , ("shutdown not admitted at the no-key snapshot", ShutdownObserved Core1 (Slot 2), otherBackup shutdown)
    , ("exact boot write cannot be refused", SuppressedApproval Core0 (Slot 1) RootPostWrite,
        snapshot [request, replaceAt 1 1 (replaceAt 3 0 root)] [maskB, maskA])
    , ("dirty unused record", DirtyUnused Core0, changed 2 72 1)
    , ("dirty zero-lane records", DirtyUnused Core0, generation0 0)
    , ("dirty final tail", DirtyUnused Core1, changed 7 20 1)
    , malformed0 "nonzero record reserved word" (replaceAt 7 1 request)
    , malformed0 "physical failure is not a success status" (replaceAt 3 0 request)
    , malformed0 "nonbackup argument2 must be zero" (replaceAt 6 1 request)
    , malformed0 "nonbackup cannot be forwarded" (replaceAt 1 2 (replaceAt 3 0x80000000 request))
    , malformed0 "backup forwarding marker is not zero" (replaceAt 3 0 root)
    , malformed0 "backup refusal status is zero, not device failure" (replaceAt 3 0xffffff01 refusedBackup)
    , malformed0 "unrecognized site is not a guard record" (replaceAt 0 0x383 request)
    ] assertRefused
  where
    window item = (windowAddress item, windowLength item, windowRole item)
