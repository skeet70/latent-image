{-# LANGUAGE OverloadedStrings #-}
module Main where

import qualified ArmElf as E
import Control.Exception (bracket_)
import Control.Monad (forM, forM_)
import qualified Crypto.Hash.SHA256 as SHA
import qualified Data.Aeson as J
import Data.Bits (complement, xor)
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import qualified Emulation.Image4Staging as Tools
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Fixed
import qualified Replacement.FixedImage.Record as R
import Replacement.Record5Staging (decodeRecord)
import Replacement.StartupArtifact.Adapters
import Replacement.StartupArtifact.Compose
import Replacement.StartupArtifact.Joins (registeredJoins)
import Replacement.StartupArtifact.Stage (loadCanonical)
import Replacement.StartupArtifact.Targets
import Replacement.StartupArtifact.Types
import System.Directory (canonicalizePath, createDirectory)
import System.Environment (getArgs, getEnv, lookupEnv, setEnv, unsetEnv)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))

right :: Show e => Either e a -> IO a
right = either (H.failH . show) pure

check :: String -> Bool -> IO ()
check = flip H.ensure

run :: FilePath -> [String] -> IO B.ByteString
run path args = do
  (stopped, status, out, err) <- H.runBounded 180000000 (1024*1024) path args B.empty
  check (path ++ ": " ++ C.unpack (out <> err)) (not stopped && status == ExitSuccess)
  pure out

readDat :: FilePath -> IO (B.ByteString, U.Parsed)
readDat path = do
  bytes <- H.readRegular (64*1024*1024) path
  parsed <- right (U.parseContainer bytes)
  check "DAT validation" (all U.checkPassed (U.checks parsed ++ U.carriedChecks parsed))
  pure (bytes, parsed)

linked :: Int -> FilePath -> FilePath -> IO LinkedImage
linked limit bin symbols = LinkedImage <$> (ImageBytes <$> H.readRegular limit bin) <*> (SymbolBytes <$> H.readRegular 0x10000 symbols)

data Range = Range Int Int deriving (Eq, Show)

slice :: Range -> B.ByteString -> B.ByteString
slice (Range low high) = B.take (high-low) . B.drop low

splice :: Int -> B.ByteString -> B.ByteString -> B.ByteString
splice at inserted bytes = B.take at bytes <> inserted <> B.drop (at + B.length inserted) bytes

ordered :: [Range] -> [Range]
ordered = sortOn (\(Range start _) -> start)

windows :: Int -> [Range] -> Either String [Range]
windows limit ranges = go 0 (ordered ranges)
  where
    go start [] = Right [Range start limit]
    go start (Range low high : rest)
      | start <= low && low < high && high <= limit = (Range start low :) <$> go high rest
      | otherwise = Left "changed ranges overlap or leave the image"

unchangedOutside :: String -> [Range] -> B.ByteString -> B.ByteString -> IO ()
unchangedOutside layer ranges stock candidate = do
  check (layer ++ ": length") (B.length stock == B.length candidate)
  gaps <- right (windows (B.length stock) ranges)
  check (layer ++ ": bytes outside declared changes") (all (\range -> slice range stock == slice range candidate) gaps)

wordsLE :: [Word32] -> B.ByteString
wordsLE = L.toStrict . BB.toLazyByteString . foldMap BB.word32LE

reportSize :: Word32
reportSize = 96

reportBase :: Word32
reportBase = Fixed.imageBase + Fixed.headerBytes

reportName :: String
reportName = "XM1_TASK1_SD_REPORT"

emptyReport :: B.ByteString -> B.ByteString
emptyReport manifest = "T1SD" <> wordsLE [reportSize * 65536 + 1] <> SHA.hash manifest <> B.replicate 56 0

publicationRows :: B.ByteString -> B.ByteString -> Range -> [(Word32, Word32, Word32)]
publicationRows stock composed (Range low high) =
  [ (fromIntegral address, old, new)
  | address <- [low, low+4 .. high-4]
  , let offset = address - fromIntegral (targetBase Image5)
        old = U.word32At stock offset
        new = U.word32At composed offset
  , old /= new ]

bankMatches :: B.ByteString -> B.ByteString -> Bool
bankMatches payload record = B.drop (fromIntegral Fixed.headerBytes) record == payload
  && map (U.word32At record) [0,4,8,12,20,24,28] ==
     [Fixed.recordMagic, Fixed.imageBase, Fixed.headerBytes + reportSize, R.crc32 payload, end, end, 0]
  where end = reportBase + reportSize

linkEmpty :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> B.ByteString -> IO (FilePath, FilePath)
linkEmpty root clang lld nm objcopy payload = do
  let input = root </> "empty.bin"
      asm = root </> "empty.S"
      obj = root </> "empty.o"
      script = root </> "empty.ld"
      elf = root </> "empty.elf"
      body = root </> "linked-empty.bin"
      symbols = root </> "empty.symbols"
  B.writeFile input payload
  writeFile asm (unlines [".section .task1_report,\"aw\",%progbits", ".balign 32", ".global " ++ reportName,
    ".type " ++ reportName ++ ",%object", reportName ++ ":", ".incbin " ++ show input,
    ".size " ++ reportName ++ ", .-" ++ reportName])
  writeFile script (unlines ["SECTIONS {", ".task1_report " ++ U.showHexWord reportBase ++ " : {",
    "__fixed_body_start = .; KEEP(*(.task1_report)) __fixed_body_end = .; }",
    "__fixed_bss_start = __fixed_body_end; __fixed_bss_end = __fixed_bss_start;", "}"])
  let hardening = "NIX_HARDENING_ENABLE"
  inherited <- lookupEnv hardening
  _ <- bracket_ (setEnv hardening "") (maybe (unsetEnv hardening) (setEnv hardening) inherited)
    (run clang ["--target=armv7r-none-eabi", "-c", asm, "-o", obj])
  _ <- run lld ["-m", "armelf", "--entry=0", "-T", script, obj, "-o", elf]
  image <- right . E.parseElf =<< H.readRegular 0x20000 elf
  let live = filter (\section -> E.sectionAllocated section && E.sectionSize section /= 0) (E.elfSections image)
  check "fixed link contains only initialized data" (case live of
    [section] -> E.sectionName section == ".task1_report" && E.sectionType section == 1
      && E.sectionWritable section && not (E.sectionExecutable section)
      && E.sectionAddress section == reportBase && E.sectionSize section == reportSize
    _ -> False)
  check "fixed report object symbol" (case filter ((== reportName) . E.symbolName) (E.globalSymbols image) of
    [symbol] -> E.symbolKind symbol == E.ObjectSymbol && E.symbolValue symbol == reportBase && E.symbolSize symbol == reportSize
    _ -> False)
  check "fixed link has no executable segment" (E.elfEntry image == 0 && not (any E.segmentExecutable (filter E.loadSegment (E.elfSegments image))))
  _ <- run objcopy ["-O", "binary", "--only-section=.task1_report", elf, body]
  check "linked file-backed initialization" . (== payload) =<< H.readRegular 248 body
  B.writeFile symbols =<< run nm ["--numeric-sort", "--print-size", "--defined-only", elf]
  pure (body, symbols)

main :: IO ()
main = do
  args <- getArgs >>= mapM canonicalizePath
  (tools, firstStage, stageFixed, sdBuilder, clang, lld, nm, objcopy, carriers, firstBin, firstSymbols, actorBin, actorSymbols, pumpBin, pumpSymbols, heapBin, heapSymbols, official) <- case args of
    [enc,rebuild,decode,first,stage,sd,ca,ld,syms,copy,car,fb,fs,ab,actorNm,pb,ps,hb,hs,dat] ->
      pure (Tools.Tools enc rebuild decode,first,stage,sd,ca,ld,syms,copy,car,fb,fs,ab,actorNm,pb,ps,hb,hs,dat)
    _ -> H.failH "usage: bazel run //replacement/startup_artifact:task1-sd-artifact-gate -- OFFICIAL_DAT"
  work <- getEnv "XM1_RUN_WORK" >>= canonicalizePath
  result <- getEnv "XM1_RUN_RESULT"
  let root = work </> "writer-free-control"
      file = (root </>)
  createDirectory root
  scratch <- Tools.validateScratchDirectory root
  source <- loadCanonical tools scratch official
  actor <- right . deriveTask1Actor source =<< linked 0x30000 actorBin actorSymbols
  pump <- right . deriveApplicationPump source =<< linked 0x10000 pumpBin pumpSymbols
  heap <- right . deriveGeneralHeap source =<< linked (4*1024*1024) heapBin heapSymbols
  composition <- right (compose registeredJoins source [actor, pump])
  let stockParts = U.parsedParts (canonicalParsed source)
      stockFour = targetOf (canonicalTargets source) Image4
      stockFive = targetOf (canonicalTargets source) Image5
      joinedFive = targetOf (compositionTargets composition) Image5
      actorRanges = ordered [Range (fromIntegral low) (fromIntegral high) | Span Image5 (Guest low) (Guest high) <- pieceCarriers actor ++ pieceCarriers pump]
      rows = concatMap (publicationRows stockFive joinedFive) actorRanges
      guestSlice image (Range low high) = slice (Range (low - fromIntegral (targetBase Image5)) (high - fromIntegral (targetBase Image5))) image
      binding image range@(Range low high) = wordsLE [fromIntegral low, fromIntegral (high-low)] <> SHA.hash (guestSlice image range)
      manifestFor image = "XM1-TASK1-SD-V1\0" <> SHA.hash (canonicalDat source)
        <> wordsLE [Fixed.imageBase, Fixed.imageLimit, Fixed.recordFlash, Fixed.headerBytes, reportBase, reportSize]
        <> B.concat (map (binding image) actorRanges)
      manifest = manifestFor joinedFive
      payload = emptyReport manifest
      recordRange = Range (fromIntegral Fixed.imageBase) (fromIntegral (reportBase + reportSize))
      rangeBytes = fromIntegral (Fixed.recordBlocks * Fixed.blockBytes)
      stageImage4 = R.applyPublications R.Image4 (R.LoadAddress (targetBase Image4)) R.reservationPublications
  let reservation = Range (fromIntegral Fixed.imageBase) (fromIntegral Fixed.imageLimit)
      ramLimit = fromIntegral (targetBase Image5) + B.length joinedFive
  check "aligned record object in reservation" (reportBase `mod` 32 == 0 && reportBase + reportSize <= Fixed.imageLimit)
  check "three full J11/J8 carriers" (length actorRanges == 3 && length (pieceCarriers actor ++ pieceCarriers pump) == 3)
  _ <- right (windows ramLimit (reservation : actorRanges))
  check "overlap control" (isLeft (windows ramLimit (reservation : recordRange : actorRanges)))
  reservedFour <- right (stageImage4 stockFour)
  incompatible <- right (applyTargetEdits (pieceEdits heap) (canonicalTargets source))
  check "unclamped J7 heap refused" (isLeft (stageImage4 (targetOf incompatible Image4)))
  pubs <- forM rows (\(address, old, new) -> right (R.publication address old new))
  case rows of
    (address, _, _) : _ -> do
      let at = fromIntegral (address - targetBase Image5)
          bad = splice at (B.singleton (B.index stockFive at `xor` 1)) stockFive
      check "changed stock carrier preimage refused" (isLeft (R.applyPublications R.Image5 (R.LoadAddress (targetBase Image5)) pubs bad))
    _ -> H.failH "no actor/pump publications"
  check "word publications reproduce full composition" . (== joinedFive) =<< right (R.applyPublications R.Image5 (R.LoadAddress (targetBase Image5)) pubs stockFive)
  (body,symbols) <- linkEmpty root clang lld nm objcopy payload
  B.writeFile (file "identity-manifest.bin") manifest
  L.writeFile (file "publications.json") (J.encode [J.object ["address" J..= address,"old" J..= old,"new" J..= new] | (address,old,new) <- rows])
  B.writeFile (file "no-veneers.json") "[]"
  slot <- right (F.recordSlotBytes F.FirstRecord stockParts) >>= H.sha256
  _ <- run firstStage [official,firstBin,firstSymbols,file "first-stage.DAT","--load-offset","0x6000","--entry","0x6000","--expect-slot-sha256",slot]
  (firstDat, first) <- readDat (file "first-stage.DAT")
  let decode = Tools.decoderPath tools
      candidate = file "control.DAT"
  _ <- run stageFixed [Tools.encoderPath tools, Tools.rebuildPath tools, decode, file "first-stage.DAT",body,symbols,file "publications.json",file "no-veneers.json",carriers,firstSymbols,candidate]
  (dat, parsed) <- readDat candidate
  let parts = U.parsedParts parsed
      mainStart = U.stagingLength + fromIntegral (U.hMainOffset (U.parsedHeader (canonicalParsed source)))
      bankAt = mainStart + fromIntegral Fixed.recordFlash
      recordLength = fromIntegral (Fixed.headerBytes + reportSize)
      bank = B.map complement (slice (Range bankAt (bankAt+recordLength)) dat)
  four <- decodeRecord tools root "carried4" (U.partRecord4 parts)
  five <- decodeRecord tools root "carried5" (U.partRecord5 parts)
  check "decoded DAT images equal independent layouts" (four == reservedFour && five == joinedFive)
  check "DAT bank holds initialized Empty" (bankMatches payload bank)
  check "DAT reservation padding erased" (B.all (== 0) (slice (Range (bankAt+recordLength) (bankAt+rangeBytes)) dat))
  firstRows <- right . F.parseSymbols =<< H.readRegular 0x10000 firstSymbols
  buildSlot <- right (F.lookupSymbol firstRows "XM1_FIXED_IMAGE_BUILD_ID")
  let buildAt = F.firstRecordSlotOffset + fromIntegral (F.symbolAddress buildSlot)
      firstPre = U.partPreTable (U.parsedParts first)
  check "DAT first-stage change is only its build-id word" (U.word32At firstPre buildAt == complement 0xfeed1170
    && U.partPreTable parts == splice buildAt (B.map complement (wordsLE [U.word32At bank 16])) firstPre)
  let (fiveLow, fiveHigh) = U.record5Window stockParts
      absolute low high = Range (mainStart + low) (mainStart + high)
  fourExtent <- case [seg | seg <- U.partSegments stockParts, U.segId seg == 4] of
    [seg] -> let at = fromIntegral (U.segFlash seg) in pure (absolute at (at + fromIntegral (U.segFlashLen seg)))
    _ -> H.failH "canonical image4 record extent"
  unchangedOutside "DAT staging input" [Range U.mainChecksumOffset (U.mainChecksumOffset+4),
    absolute F.firstRecordSlotOffset (F.firstRecordSlotOffset+F.firstRecordSlotLength)] (canonicalDat source) firstDat
  unchangedOutside "DAT final" [Range U.mainChecksumOffset (U.mainChecksumOffset+4), absolute buildAt (buildAt+4),
    fourExtent, absolute fiveLow fiveHigh, Range bankAt (bankAt+rangeBytes)] firstDat dat
  _ <- run sdBuilder [decode,"build",official,file "stock-sd"]
  _ <- run sdBuilder [decode,"build",official,"--candidate",candidate,file "control-sd"]
  stockBoot <- H.readRegular (32*1024*1024) (file "stock-sd/ffboot.bin")
  candidateBoot <- H.readRegular (32*1024*1024) (file "control-sd/ffboot.bin")
  let actualBank = slice recordRange candidateBoot
      fourBase = fromIntegral (targetBase Image4)
      preload = 0x6a97e8
      reservationWords = [Range at (at+4) | R.Publication _ atWord _ _ <- R.reservationPublications, let at = fromIntegral atWord]
      sliceAt at bytes = slice (Range at (at+B.length bytes)) candidateBoot
  check "stock SD preload word" (U.word32At stockFour (preload-fourBase) == 0xebfffdcb)
  check "candidate SD preload and clamp" (sliceAt fourBase four == splice (preload-fourBase) (wordsLE [0xe3a00000]) four && U.word32At candidateBoot 0x61c008 == 1)
  check "candidate SD whole image5" (sliceAt (fromIntegral (targetBase Image5)) five == joinedFive)
  forM_ actorRanges (\range -> check "SD full linked carrier" (slice range candidateBoot == guestSlice joinedFive range))
  check "SD bank independently decodes to Empty" (actualBank == bank && bankMatches payload actualBank)
  unchangedOutside "FFBOOT" (recordRange : actorRanges ++ reservationWords) stockBoot candidateBoot
  ffsys <- H.readRegular 4096 (file "control-sd/ffsys.bin")
  check "FFSYS remains stock" . (== ffsys) =<< H.readRegular 4096 (file "stock-sd/ffsys.bin")
  let altered = splice 56 (wordsLE [1]) payload
      other = emptyReport (manifestFor stockFive)
      otherRecord bodyBytes = splice 12 (wordsLE [R.crc32 bodyBytes]) (B.take (fromIntegral Fixed.headerBytes) bank) <> bodyBytes
  check "mismatched linked identity refused even with correct CRC" (not (bankMatches payload (otherRecord other)))
  check "altered Empty refused even with correct CRC" (not (bankMatches payload (otherRecord altered)))
  datDigest <- H.sha256 dat
  ffbootDigest <- H.sha256 candidateBoot
  stockBootDigest <- H.sha256 stockBoot
  systemDigest <- H.sha256 ffsys
  identity <- H.sha256 manifest
  L.writeFile (result </> "verdict.json") (J.encode (J.object
    ["status" J..= ("writer-free-control" :: String), "record_address" J..= reportBase, "object_bytes" J..= reportSize,
     "identity" J..= identity, "dat_sha256" J..= datDigest, "ffboot_sha256" J..= ffbootDigest,
     "stock_ffboot_sha256" J..= stockBootDigest, "ffsys_sha256" J..= systemDigest,
     "image5_publications" J..= length rows,
     "carriers" J..= [[low,high] | Range low high <- actorRanges]]))
  putStrLn "writer-free DAT and FFBOOT agree with the independent layout and controls"
