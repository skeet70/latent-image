{-# LANGUAGE OverloadedStrings #-}
-- | Admission of an input DAT against a reference, on synthetic containers whose section tables
-- place every component in its own 128 KiB window, the bank record checks at the layout's
-- reservation, and the RAM-dump code comparison.
module Main where

import Control.Exception (IOException, try)
import Control.Monad (unless)
import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Maybe (isNothing)
import Data.Word (Word32)
import Numeric (showHex)
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as L
import qualified Replacement.FixedImage.Record as R
import RecoveryFirmware (Firmware, readFirmware)
import SdRamImage
import System.Environment (getEnv)
import System.FilePath ((</>))

mainLength :: Int
mainLength = 0xb00000

-- | Segment flash windows 0..7: loaders A and B, resources 2 and 3, images 4 and 5, plain, reserved.
windows :: [Word32]
windows = [0x80000,0xa0000,0xc0000,0xe0000,0x160000,0x180000,0x1a0000,0x1c0000]

put :: Int -> B.ByteString -> B.ByteString -> B.ByteString
put offset value bytes = B.take offset bytes <> value <> B.drop (offset + B.length value) bytes

flip' :: Int -> B.ByteString -> B.ByteString
flip' offset bytes = put offset (B.singleton (complement (B.index bytes offset))) bytes

-- | Flash media with the section table at `0x140000`.
media :: B.ByteString
media = foldr (\(offset,value) bytes -> put offset (U.putWord32 value) bytes) (B.replicate mainLength 0) $
  [(0x140000,0x4061c040),(0x140004,0x4061c010),(0x140040+8*36,0xffffffff)]
  ++ concat [[(entry,fromIntegral index),(entry+20,flash),(entry+24,0x20000)] | (index,flash) <- zip [0 :: Int ..] windows, let entry = 0x140040+36*index]

-- | A container around `flash`, with its checksums.
container :: B.ByteString -> B.ByteString
container flash =
  let body = B.map complement flash
      header = foldr (\(offset,value) bytes -> put offset (U.putWord32 value) bytes) (B.replicate U.stagingLength 0)
        [ (0,4),(0x240,fromIntegral mainLength),(0x244,fromIntegral mainLength),(0x250,fromIntegral mainLength)
        , (U.mainChecksumOffset,U.mainChecksum body),(0x24c,U.auxChecksum B.empty),(0x258,U.auxChecksum B.empty) ]
  in header <> body

load :: FilePath -> String -> B.ByteString -> IO Firmware
load directory name bytes = do
  let path = directory </> name
  B.writeFile path bytes
  readFirmware path

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

changed :: Either Refusal Admitted -> Either Refusal [Component]
changed = fmap admittedChanged

main :: IO ()
main = do
  directory <- getEnv "TEST_TMPDIR"
  reference <- load directory "reference.DAT" (container media)
  let admitted name flash = admitInput reference <$> load directory name (container flash)
  same <- admitted "same.DAT" media
  expect "an identical input changes no component" (changed same == Right [])
  loader <- admitted "loader-a.DAT" (flip' 0x80010 media)
  expect "a loader-A difference is admitted as LoaderA" (changed loader == Right [LoaderA])
  several <- admitted "several.DAT" (flip' 0x40100 (flip' 0x160010 (flip' 0x180010 (flip' 0x900100 media))))
  expect "boot-record, image and bank differences are admitted" (changed several == Right [BootRecords,Image4,Image5,BankRecordWindow])
  resource <- admitted "resource-2.DAT" (flip' 0xc0010 media)
  expect "a resource-2 difference is refused" (changed resource == Left (MediaOutsideComponents 0xc0010))
  plain <- admitted "plain.DAT" (flip' 0x1a0004 (flip' 0x160010 media))
  expect "a plain-image difference is admitted beside an image difference" (changed plain == Right [Image4,PlainImageWindow])
  table <- admitted "table.DAT" (flip' 0x140300 media)
  expect "a section-table difference is refused" (changed table == Left (MediaOutsideComponents 0x140300))
  config <- admitted "config.DAT" (flip' 0x100 media)
  expect "a configuration difference is refused" (changed config == Left (MediaOutsideComponents 0x100))
  beyond <- admitted "beyond-bank.DAT" (flip' 0xa60000 media)
  expect "a difference after the bank window is refused" (changed beyond == Left (MediaOutsideComponents 0xa60000))
  identity <- admitInput reference <$> load directory "identity.DAT" (put 0x10 (B.singleton 1) (container media))
  expect "a container identity difference is refused" (changed identity == Left (ContainerHeaderDiffers 0x10))
  bankRecords
  codeComparison
  failureCodeOption
  putStrLn "sd-ram-image tests passed"

-- | A 256-byte body under a record header in an otherwise erased window.
bankRecords :: IO ()
bankRecords = do
  let body = B.pack (map fromIntegral [0 .. 255 :: Int])
      size = L.headerBytes + fromIntegral (B.length body)
      record base end bytes = B.concat (map U.putWord32 [L.recordMagic, base, size, R.crc32 bytes, 7, base + size, end, 0]) <> bytes
      erased = B.replicate 4096 0xff
      accepted = record L.imageBase L.imageLimit body
      refused name window = do
        result <- try (bankRecord window) :: IO (Either IOException (Maybe BankRecord))
        expect name (either (const True) (const False) result)
  found <- bankRecord (accepted <> erased)
  expect "a record at the layout's base with BSS to its limit is read"
    (fmap bankLoad found == Just L.imageBase && fmap bankBssEnd found == Just L.imageLimit && fmap bankLength found == Just size)
  none <- bankRecord erased
  expect "an erased window holds no record" (isNothing none)
  refused "a record loading at the superseded base 0xa9b880 is refused" (record 0xa9b880 (0xa9b880 + size) body <> erased)
  refused "BSS past the layout's limit is refused" (record L.imageBase (L.imageLimit + 4) body <> erased)
  refused "a body that differs from its CRC is refused" (B.init accepted <> B.singleton 0 <> erased)
  refused "a byte after the record is refused" (accepted <> B.singleton 0 <> erased)

-- | A parent holding the stock words the option replaces, over erased record space.
failureCodeOption :: IO ()
failureCodeOption = do
  let words' = [(0x1f14,0xebffffb3),(0x1f54,0xebffffa3),(0x1f8c,0xebffff95),(0x1fd4,0xebffff83),(0x2028,0x0afffff8),(0x1f88,0x1a000009)]
      parent = foldr (\(offset,value) bytes -> put offset (U.putWord32 value) bytes) (B.replicate 0x8000 0xff) words'
      entries = [0xea000004,0xea000003,0xea000002,0xea000001,0xeb000000,0xeaffeffd]
      routineBytes = B.concat (map U.putWord32 entries) <> B.replicate 8 0x5a
      expected forced = put 0x6000 routineBytes $ foldr (\(offset,value) bytes -> put offset (U.putWord32 value) bytes) parent
        ([(0x1f14,0xea001039),(0x1f54,0xea00102a),(0x1f8c,0xea00101d),(0x1fd4,0xea00100c),(0x2028,0x0a000ff8)] ++ forced)
      refused result = either (const True) (const False) <$> (try result :: IO (Either IOException B.ByteString))
  routine <- either (ioError . userError) pure (failureRoutine routineBytes)
  plain <- addFailureCodes routine Nothing parent
  expect "the option writes five branches and the routine, and nothing else" (plain == expected [])
  forced <- addFailureCodes routine (Just Trailer) parent
  expect "a forced trailer failure also drops the test at 0x1f88" (forced == expected [(0x1f88,0xe320f000)])
  sequence_
    [ refused (addFailureCodes routine Nothing (flip' offset parent)) >>= expect ("a parent that differs at " ++ showHex offset " is refused")
    | offset <- [0x1f14,0x1f54,0x1f8c,0x1fd4,0x2028,0x6000,0x6fff] ]
  expect "an image without the entry table is refused" (either (const True) (const False) (failureRoutine (B.replicate 32 0)))

-- | An image with a bank record of 0x40 bytes at `imageBase` and two decomp function rows.
codeComparison :: IO ()
codeComparison = do
  let at offset = fromIntegral (L.imageBase + offset) :: Int
      bank = B.concat (map U.putWord32 [0x584d314f, L.imageBase, 0x40, 0, 0, L.imageBase + 0x40, L.imageBase + 0x40, 0])
      image = put (at 0) bank (B.replicate 0xb00000 0)
      rows = "sym\tx\ny\nrange\tmain\tstream-0016025c\t0x00001000\t0\t16\t00\tFUN_00001000\nrange\tkernel0\tkernel0\t0x00002000\t0\t8\t00\tFUN_00002000\n"
  functions <- either (ioError . userError) pure (parseFunctionRanges rows)
  expect "function rows parse with address, size and name" (functions == [CodeRange 0x1000 16 "FUN_00001000", CodeRange 0x2000 8 "FUN_00002000"])
  expect "the image's bank record is a code range" (bankCodeRange image [] == Just (CodeRange L.imageBase 0x40 "bank record"))
  let ranges = functions ++ maybe [] pure (bankCodeRange image [])
      compared ram = map (\d -> (rangeName (differingRange d), differingBytes d)) <$> codeDifferences ranges image ram
  expect "data and BSS writes outside code ranges leave code intact" (compared (flip' 0x1010 (flip' (at 0x40) image)) == Right [])
  expect "a rewritten function byte is reported" (compared (flip' 0x2007 (flip' 0x1003 image)) == Right [("FUN_00001000",1),("FUN_00002000",1)])
  expect "a rewritten bank byte is reported" (compared (flip' (at 0x20) image) == Right [("bank record",1)])
  expect "a dump of another length is refused" (either (const True) (const False) (codeDifferences ranges image (B.take 0x1000 image)))
  expect "a range past the image is refused" (either (const True) (const False) (codeDifferences [CodeRange 0xaffff8 16 "past"] image image))
  let hex8 offset = let digits = showHex (L.imageBase + offset) "" in BC.pack (replicate (8 - length digits) '0' ++ digits)
      sections = B.concat
        [ "Section Headers:\n  [Nr] Name              Type            Address  Off    Size   ES Flg Lk Inf Al\n"
        , "  [ 0]                   NULL            00000000 000000 000000 00      0   0  0\n"
        , "  [ 1] .text             PROGBITS        ", hex8 0x20, " 05a420 000010 00  AX  0   0  4\n"
        , "  [ 2] .data             PROGBITS        ", hex8 0x30, " 05a430 000010 00  WA  0   0  8\n"
        , "  [ 3] .bss              NOBITS          ", hex8 0x40, " 05a440 000010 00 WAR  0   0  8\n"
        , "  [ 4] .rel.data         REL             00000000 05a450 000008 08   I  5   2  4\n" ]
  writable <- either (ioError . userError) pure (parseWritableSections sections)
  expect "writable sections are read from llvm-readelf -S text" (writable == [L.imageBase + 0x30, L.imageBase + 0x40])
  let bounded = maybe [] pure (bankCodeRange image writable)
      boundedDifferences ram = map differingBytes <$> codeDifferences bounded image ram
  expect "the bank range ends at its first writable section" (bounded == [CodeRange L.imageBase 0x30 "bank record"])
  expect "a .data write inside the record is not a code difference" (boundedDifferences (flip' (at 0x34) image) == Right [])
  expect "a .text write is" (boundedDifferences (flip' (at 0x24) image) == Right [1])
