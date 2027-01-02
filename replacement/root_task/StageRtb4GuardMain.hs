{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Exception (bracketOnError)
import Control.Monad (forM, forM_)
import Data.Aeson (Value, encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.List (sortOn)
import Data.Word (Word32)
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import qualified Replacement.FixedImage.ChargerRefusal as Charger
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.FixedImage.Record as R
import qualified Replacement.RootTask.NandGuards as G
import qualified Replacement.RootTask.OperationLog as Log
import qualified Replacement.RootTask.Rtb4Receipt as Rtb4
import System.Directory (createDirectory, createDirectoryIfMissing, doesPathExist, removeDirectoryRecursive, renameDirectory)
import System.Environment (lookupEnv)
import System.FilePath (dropTrailingPathSeparator, normalise, takeDirectory, (</>))
import System.IO (IOMode (ReadMode), withBinaryFile)
import System.Posix.Temp (mkdtemp)

parentDigest, guardedDigest, sysDigest :: String
parentDigest = "62eee8f3fbddde76bc387cbca1100ee781be6d54ded9f7d6aeefa95f3704fbc6"
guardedDigest = "538be635f245919c5f4db6e315124f69a07d8765027fcc544d06bee89ab6f4e0"
sysDigest = "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"

sdLifecycleDigest :: String
sdLifecycleDigest = "c6c561662f04eea6dc3b4e299a178b0af23150bed19135c69ddb2857fba5e1fa"

bodyStart, guardBase, guardLanes, guardStacks, guardEnd, challengeAddress, receiptAddress, bankEnd :: Word32
bodyStart = Layout.imageBase + Layout.headerBytes
guardBase = 0x00acb400
guardLanes = 0x00acf000
guardStacks = 0x00acf400
guardEnd = 0x00acf800
challengeAddress = 0x00acffe0
receiptAddress = 0x00ad0000
bankEnd = 0x00ad1880

guardExtent, challengeBytes, laneBytes :: Int
guardExtent = fromIntegral (guardEnd - guardBase)
challengeBytes = 16
laneBytes = 512

data BackupRow = BackupRow Word32 Word32 Word32 Word32

backupRows :: [BackupRow]
backupRows =
  [ BackupRow 0x22 0 0 0xaca62c
  , BackupRow 5 0xf0 0 0x6a5c90
  , BackupRow 7 0 1 0x6a5b34
  , BackupRow 7 0 1 0x69d0c0
  ]

data Edit = Edit Word32 B.ByteString B.ByteString

sha :: B.ByteString -> String
sha = SHA.sha256Hex . SHA.sha256

checked :: Either String a -> IO a
checked = either H.failH pure

wordEdit :: G.Change -> Edit
wordEdit (G.Change site old new) = Edit site (U.putWord32 old) (U.putWord32 new)

composeEdits :: B.ByteString -> [Edit] -> IO B.ByteString
composeEdits parent edits = B.concat <$> paint 0 (sortOn offset edits)
  where
    offset (Edit site _ _) = site
    paint cursor [] = pure [B.drop (fromIntegral cursor) parent]
    paint cursor (Edit site old new : rest) = do
      let end = site + fromIntegral (B.length old)
      H.ensure (site >= cursor && B.length new == B.length old && G.sliceOf parent site end == old)
        ("unexpected or overlapping RTB4 edit at " ++ U.showHexWord site)
      suffix <- paint end rest
      pure (G.sliceOf parent cursor site : new : suffix)

checkBackupCallers :: B.ByteString -> IO ()
checkBackupCallers parent = do
  let field key = G.sliceOf parent (0x7c9b54 + 6 * key) (0x7c9b5a + 6 * key)
      callTo site target = H.ensure (G.callsTo parent site target) ("unexpected retained call at " ++ U.showHexWord site)
  forM_ backupRows $ \(BackupRow _ _ _ ret) -> callTo (ret - 4) (G.guardEntry G.backupGuard)
  forM_ [(0xaca630, 0xacb2ec), (0xaca638, 0xacb264), (0xaca63c, 0x69cfa4)] (uncurry callTo)
  H.ensure (map (G.wordAt parent) [0xaca61c, 0xaca620, 0xaca624, 0xaca62c, 0xaca634] ==
    [0xe3a00022, 0xe3a01000, 0xe3a02000, 0xe3a00013, 0xe3a00014]) "owned Root backup arguments or continuation differ"
  H.ensure (map field [0x22, 5, 7] == map B.pack [[0,104,0,1,0,0], [0,96,0,8,0xf0,0], [0,96,2,1,0,0]])
    "retained backup field encodings differ"

guardEdits :: B.ByteString -> B.ByteString -> [F.Symbol] -> IO [Edit]
guardEdits parent guard names = do
  let symbol name = checked (F.lookupSymbol names name)
      exact name address bytes = do
        s <- symbol name
        H.ensure (F.symbolAddress s == address && F.symbolSize s == bytes) (name ++ " differs from the guard layout")
      linked name minimumSize = do
        s <- symbol name
        let address = F.symbolAddress s
            size = F.symbolSize s
        H.ensure (address >= guardBase && address `mod` 4 == 0 && size >= minimumSize && size `mod` 4 == 0 &&
          toInteger address + toInteger size <= toInteger guardLanes) (name ++ " leaves the linked guard code and tables")
        pure s
      rows = G.nandGuards ++ [G.backupGuard]
      wordsOf s = let offset = F.symbolAddress s - guardBase in
        map (G.wordAt guard) [offset, offset + 4 .. offset + F.symbolSize s - 4]
      admissions = concat [[key, value, mode, ret] | BackupRow key value mode ret <- backupRows]
      stockEntries = map G.guardEntry rows ++ [Charger.entry, 0x64c5e0]
  start <- F.symbolAddress <$> symbol "__rtb4_guard_start"
  end <- F.symbolAddress <$> symbol "__rtb4_guard_end"
  H.ensure (start == guardBase && end == guardEnd && B.length guard == guardExtent) "guard flat file differs from its linked extent"
  exact "XM1_RTB4_GUARD_LANES" guardLanes (2 * fromIntegral laneBytes)
  exact "XM1_C1_GUARD_STACKS" guardStacks 1024
  H.ensure (B.all (== 0) (G.sliceOf guard (guardLanes - guardBase) (guardEnd - guardBase)))
    "linked guard lanes or stacks are not zeroed"
  addresses <- linked "XM1_C1_GUARD_ADDRESSES" 4
  admitted <- linked "XM1_C1_GUARD_BACKUP_ADMITTED" 4
  H.ensure (wordsOf addresses == stockEntries) "linked guard addresses differ from stock entries"
  H.ensure (wordsOf admitted == admissions) "linked backup admissions differ from the four RTB4 rows"
  entries <- forM rows $ \row -> do
    let name = G.guardName row
        site = G.guardEntry row
    H.ensure (G.wordAt parent site == G.guardStock row) ("stock guard preimage differs: " ++ name)
    s <- linked ("xm1_c1_guard_" ++ name) 4
    let target = F.symbolAddress s
    H.ensure (G.wordAt guard (target - guardBase) /= 0) ("empty linked guard entry: " ++ name)
    branch <- checked (G.jump site target)
    pure (s, wordEdit (G.Change site (G.guardStock row) branch))
  let occupied = sortOn F.symbolAddress (addresses : admitted : map fst entries)
  forM_ (zip occupied (drop 1 occupied)) $ \(a, b) ->
    H.ensure (F.symbolAddress a + F.symbolSize a <= F.symbolAddress b) ("overlapping guard symbol: " ++ F.symbolName a)
  pure (map snd entries)

stage :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stage guardPath symbolsPath bootPath sysPath outPath = do
  let outDir = dropTrailingPathSeparator (normalise outPath)
  requireFresh outDir
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha parent == parentDigest && sha sys == sysDigest) "guard staging requires the frozen RTB4 SD pair"
  guard <- H.readRegular guardExtent guardPath
  names <- H.readRegular 0x400000 symbolsPath >>= checked . F.parseSymbols
  let parentSlice = G.sliceOf parent
      bankBase = Layout.imageBase
      bankBytes = bankEnd - bankBase
      challengeEnd = challengeAddress + fromIntegral challengeBytes
      oldChallenge = parentSlice challengeAddress challengeEnd
      oldGuard = parentSlice guardBase guardEnd
      header = parentSlice bankBase bodyStart
      priorBody = parentSlice bodyStart bankEnd
      priorBuild = G.sliceOf header 16 20
      initial = Rtb4.initialReceipt
  H.ensure (B.all (== 0) oldGuard && B.all (== 0) (parentSlice guardEnd challengeAddress) &&
    B.all (== 0) (parentSlice challengeEnd receiptAddress) &&
    parentSlice receiptAddress bankEnd == initial) "guard fill, receipt or challenge padding differs from frozen RTB4"
  checkBackupCallers parent
  branches <- guardEdits parent guard names
  checked (G.rtb4StockCommandPaths parent)
  (logSite, logOld, logNew) <- checked (Log.closeOperationLog parent)
  nonce <- withBinaryFile "/dev/urandom" ReadMode (`B.hGet` challengeBytes)
  H.ensure (B.length nonce == challengeBytes && B.any (/= 0) nonce && nonce /= oldChallenge)
    "RTB4 guard challenge source is empty or repeated the parent"
  let identity = B.concat
        [priorBuild, parentSlice bodyStart guardBase, guard, parentSlice guardEnd challengeAddress, nonce, parentSlice challengeEnd bankEnd]
      body = B.drop (B.length priorBuild) identity
      build = R.crc32 identity
  H.ensure (map (G.wordAt header) [0, 4, 8, 20, 24, 28] == [Layout.recordMagic, bankBase, bankBytes, bankEnd, bankEnd, 0] &&
    B.length body == fromIntegral (bankEnd - bodyStart)) "RTB4 guard changed fixed-bank bounds"
  H.ensure (build /= G.wordAt header 16 && G.wordAt header 12 == R.crc32 priorBody) "RTB4 fixed-bank build ID or parent CRC differs"
  let edits = Edit (bankBase + 12) (G.sliceOf header 12 20) (U.putWord32 (R.crc32 body) <> U.putWord32 build)
        : Edit guardBase oldGuard guard
        : Edit challengeAddress oldChallenge nonce
        : wordEdit (G.Change logSite logOld logNew)
        : branches
  boot <- composeEdits parent edits
  H.ensure (Log.logClosed boot) "emitted RTB4 operation-log gate did not close"
  _ <- checked (Charger.prove boot)
  let hexByte byte = case showHex byte "" of
        [digit] -> ['0', digit]
        digits -> digits
      nonceHex = concatMap hexByte (B.unpack nonce)
      manifest = object
        [ "card_use" .= ("review-required" :: String), "parent_ffboot_sha256" .= parentDigest
        , "ffboot_sha256" .= sha boot, "ffsys_sha256" .= sysDigest, "body_sha256" .= sha body
        , "bank_base" .= bankBase, "bank_bytes" .= bankBytes
        , "changed_extent_bytes" .= sum [B.length new | Edit _ _ new <- edits]
        , "build_id" .= build, "entry" .= bodyStart, "callback_entry" .= (0x69cc18 :: Word32)
        , "challenge_address" .= challengeAddress, "challenge_hex" .= nonceHex
        , "record_address" .= receiptAddress, "record_uncached" .= (receiptAddress + 0x40000000)
        , "record_bytes" .= Rtb4.receiptBytes, "initial_record_sha256" .= sha initial
        , "site_dictionary_revision" .= (1 :: Int), "clock_address" .= (0x400c0800 :: Word32)
        , "marker_policy" .= ("retained-stock-void" :: String), "guard_abi_revision" .= (1 :: Int)
        , "guard_base" .= guardBase, "guard_extent_bytes" .= guardExtent, "guard_lanes_address" .= guardLanes
        , "guard_lane_bytes" .= laneBytes, "guard_sha256" .= sha guard
        ]
  workspace <- maybe "." id <$> lookupEnv "BUILD_WORKSPACE_DIRECTORY"
  let used = workspace </> "private-data" </> "sessions" </> "rtb4-guard-challenges"
  createDirectoryIfMissing True used
  createDirectory (used </> nonceHex)
  publish outDir boot sys manifest

stageSdLifecycle :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageSdLifecycle observerPath symbolsPath bootPath sysPath outPath = do
  let outDir = dropTrailingPathSeparator (normalise outPath)
      latch = 0x00acffc0
      extent = fromIntegral (challengeAddress - guardEnd)
  requireFresh outDir
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha parent == guardedDigest && sha sys == sysDigest) "SD lifecycle observer requires the exact guarded RTB4 pair"
  observer <- H.readRegular extent observerPath
  let observerHash = sha observer
  H.ensure (observerHash == sdLifecycleDigest) "SD lifecycle observer differs from the reviewed bytes"
  names <- H.readRegular 0x10000 symbolsPath >>= checked . F.parseSymbols
  request <- checked (F.lookupSymbol names "xm1_rtb4_note_abort_request")
  clear <- checked (F.lookupSymbol names "xm1_rtb4_note_initialized_clear")
  flag <- checked (F.lookupSymbol names "XM1_RTB4_SD_ABORT_SEEN")
  nonce <- withBinaryFile "/dev/urandom" ReadMode (`B.hGet` challengeBytes)
  let requestPc = F.symbolAddress request
      clearPc = F.symbolAddress clear
      oldObserver = G.sliceOf parent guardEnd challengeAddress
      oldBody = G.sliceOf parent bodyStart bankEnd
      oldBuild = G.wordAt parent (Layout.imageBase + 16)
      oldNonce = G.sliceOf parent challengeAddress (challengeAddress + fromIntegral challengeBytes)
      body = G.sliceOf parent bodyStart guardEnd <> observer <> nonce <>
        G.sliceOf parent (challengeAddress + fromIntegral challengeBytes) bankEnd
      build = R.crc32 (U.putWord32 oldBuild <> body)
      header = Layout.imageBase + 12
  H.ensure (B.length observer == extent && B.all (== 0) oldObserver &&
    F.symbolAddress flag == latch && F.symbolSize flag == 4 &&
    B.all (== 0) (B.drop (fromIntegral (latch - guardEnd)) observer))
    "SD lifecycle observer or zero latch leaves the guarded padding"
  H.ensure (requestPc == guardEnd && F.symbolSize request == 32 &&
    clearPc == requestPc + F.symbolSize request && F.symbolSize clear == 36 &&
    B.all (== 0) (G.sliceOf observer (clearPc + F.symbolSize clear - guardEnd) (latch - guardEnd)))
    "SD lifecycle observer code layout differs"
  H.ensure (G.callsTo parent 0x71fb60 0x6f5480 && G.wordAt parent 0x6fae5c == 0xe52db004)
    "SD lifecycle stock preimages differ"
  H.ensure (G.wordAt parent header == R.crc32 oldBody && build /= oldBuild &&
    B.length nonce == challengeBytes && B.any (/= 0) nonce && nonce /= oldNonce)
    "SD lifecycle observer does not bind a distinct valid bank"
  abortCall <- checked (G.call 0x71fb60 requestPc)
  clearBranch <- checked (G.jump 0x6fae5c clearPc)
  boot <- composeEdits parent
    [ Edit header (G.sliceOf parent header (header + 8)) (U.putWord32 (R.crc32 body) <> U.putWord32 build)
    , Edit guardEnd oldObserver observer
    , Edit challengeAddress oldNonce nonce
    , wordEdit (G.Change 0x71fb60 (G.wordAt parent 0x71fb60) abortCall)
    , wordEdit (G.Change 0x6fae5c 0xe52db004 clearBranch)
    ]
  publish outDir boot sys (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= guardedDigest
    , "ffboot_sha256" .= sha boot, "ffsys_sha256" .= sha sys, "build_id" .= build
    , "observer_sha256" .= observerHash, "abort_seen_uncached" .= (latch + 0x40000000)
    ])

stageSdDry :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stageSdDry probePath symbolsPath bootPath sysPath outPath = do
  let outDir = dropTrailingPathSeparator (normalise outPath)
      parentPin = "bed9b45748e73b48191e2c63d9d1e0546207150fd5cdd03e21fae3395841752e"
      base = 0x00acf844
      state = 0x00acffa0
      limit = 0x00acffc0
      extent = fromIntegral (limit - base)
      hooks =
        [ (0x6fa70c, 0xebffe87f, G.call, "read")
        , (0x6fa248, 0xebffe8e1, G.call, "write")
        , (0x6f4b24, 0xe24bd020, G.jump, "read_exit")
        , (0x6f4908, 0xe24bd020, G.jump, "write_exit")
        , (0x71fb60, 0xeb0ebf26, G.call, "abort")
        , (0x6fae5c, 0xea0f526f, G.jump, "clear")
        , (0x712224, 0x1a000000, G.jump, "attach")
        , (0x71fa68, 0xebff8478, G.call, "mount")
        , (0x71ff08, 0xea000003, G.jump, "handoff")
        ]
  requireFresh outDir
  parent <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  H.ensure (sha parent == parentPin && sha sys == sysDigest) "SD dry probe requires the exact lifecycle observer pair"
  probe <- H.readRegular extent probePath
  names <- H.readRegular 0x10000 symbolsPath >>= checked . F.parseSymbols
  slot <- checked (F.lookupSymbol names "XM1_RTB4_SD_DRY")
  let prior = G.sliceOf parent base limit
  H.ensure (B.length probe == extent && B.all (== 0) prior &&
    F.symbolAddress slot == state && F.symbolSize slot == 12 &&
    B.all (== 0) (B.drop (fromIntegral (state - base)) probe)) "SD dry probe exceeds its reservation"
  branches <- forM hooks $ \(site, old, transfer, name) -> do
    symbol <- checked (F.lookupSymbol names ("xm1_rtb4_dry_" ++ name))
    let pc = F.symbolAddress symbol
        size = F.symbolSize symbol
    H.ensure (pc >= base && pc < state && pc `mod` 4 == 0 && size >= 4 && size `mod` 4 == 0 && size <= state - pc &&
      G.wordAt probe (pc - base) /= 0) ("SD dry probe hook leaves its code: " ++ name)
    wordEdit . G.Change site old <$> checked (transfer site pc)
  let header = Layout.imageBase + 12
      oldBuild = G.wordAt parent (header + 4)
      endNonce = challengeAddress + fromIntegral challengeBytes
  nonce <- withBinaryFile "/dev/urandom" ReadMode (`B.hGet` challengeBytes)
  let body = G.sliceOf parent bodyStart base <> probe <> G.sliceOf parent limit challengeAddress <> nonce <>
        G.sliceOf parent endNonce bankEnd
      build = R.crc32 (U.putWord32 oldBuild <> body)
  H.ensure (G.wordAt parent header == R.crc32 (G.sliceOf parent bodyStart bankEnd) && build /= oldBuild &&
    B.length nonce == challengeBytes && B.any (/= 0) nonce && nonce /= G.sliceOf parent challengeAddress endNonce)
    "SD dry probe does not bind a distinct valid bank"
  boot <- composeEdits parent
    ( Edit header (G.sliceOf parent header (header + 8)) (U.putWord32 (R.crc32 body) <> U.putWord32 build)
    : Edit base prior probe
    : Edit challengeAddress (G.sliceOf parent challengeAddress endNonce) nonce
    : branches)
  publish outDir boot sys (object
    [ "card_use" .= ("emulator-only" :: String), "parent_ffboot_sha256" .= parentPin
    , "ffboot_sha256" .= sha boot, "ffsys_sha256" .= sysDigest, "build_id" .= build
    , "sd_dry_sha256" .= sha probe, "sd_dry_state_uncached" .= (state + 0x40000000)
    ])

requireFresh :: FilePath -> IO ()
requireFresh path = do
  occupied <- doesPathExist path
  H.ensure (not occupied) "RTB4 guard OUTDIR must not exist"

publish :: FilePath -> B.ByteString -> B.ByteString -> Value -> IO ()
publish outDir boot sys manifest =
  bracketOnError (mkdtemp (takeDirectory outDir </> ".rtb4-guard-stage-")) removeDirectoryRecursive $ \pending -> do
    B.writeFile (pending </> "ffboot.bin") boot
    B.writeFile (pending </> "ffsys.bin") sys
    L.writeFile (pending </> "root-rtb4-guard-sd.json") (encode manifest <> "\n")
    requireFresh outDir
    renameDirectory pending outDir

main :: IO ()
main = H.callerArguments 5 >>= \args -> case args of
  [guard, symbols, boot, sys, outDir] -> stage guard symbols boot sys outDir
  ["--observe-sd-lifecycle", observer, symbols, boot, sys, outDir] -> stageSdLifecycle observer symbols boot sys outDir
  ["--probe-sd-admission", probe, symbols, boot, sys, outDir] -> stageSdDry probe symbols boot sys outDir
  _ -> H.failH "usage: stage-rtb4-guard [--observe-sd-lifecycle | --probe-sd-admission] LINKED_BIN LINKED_SYMBOLS PARENT_FFBOOT PARENT_FFSYS OUTDIR"
