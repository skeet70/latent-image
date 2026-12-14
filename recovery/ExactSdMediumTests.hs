module Main (main) where

import Control.Exception (IOException, try)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import ExactSdMedium
import System.Environment (getEnv)
import System.FilePath ((</>))
import System.IO (IOMode(ReadMode, ReadWriteMode), withBinaryFile)

check :: String -> Bool -> IO ()
check label ok = unless ok (fail label)

refuses :: String -> IO a -> IO ()
refuses label action = do
  result <- try (action >> pure ()) :: IO (Either IOException ())
  case result of Left _ -> pure (); Right () -> fail (label ++ " unexpectedly passed")

readFileMedium :: MediaInstance -> FilePath -> ByteCount -> SectorBytes -> ReadMedium
readFileMedium instanceId path bytes sector = ReadMedium $ \use ->
  withBinaryFile path ReadMode (use instanceId bytes sector)

writeFileMedium :: IO () -> MediaInstance -> FilePath -> ByteCount -> SectorBytes -> WriteMedium
writeFileMedium preflight instanceId path bytes sector = WriteMedium $ \use ->
  withBinaryFile path ReadWriteMode (use instanceId bytes sector preflight)

main :: IO ()
main = do
  work <- getEnv "TEST_TMPDIR"
  byId <- either fail pure (readerById "/dev/disk/by-id/fixture-reader")
  mark <- either fail pure (cardMark "fixture-one")
  other <- either fail pure (cardMark "fixture-two")
  let selected = Custody byId mark
      first = MediaInstance "host-boot-a" "/dev/sdx" 13 21 8 []
      inserted = MediaInstance "host-boot-a" "/dev/sdy" 14 22 9 []
      lengthBytes = 4096
      bytes = ByteCount lengthBytes
      sector = SectorBytes 512
      prefix = B.pack [0..255] <> B.pack [255,254..0]
      wanted = prefix <> B.replicate 3584 0
      initial = B.replicate 4096 0xff
      digest = digestOf wanted
      spec = MediumSpec bytes sector digest
      target = work </> "whole-medium.fixture"
      attempt = readFileMedium inserted target bytes sector
      firstRead = readFileMedium first target bytes sector
      firstWrite = writeFileMedium (pure ()) first target bytes sector
      changedGeneration = first {diskSequence=9}
      failedFirstVerification = ReadMedium $ \use -> do
        current <- B.readFile target
        let opened = if current == wanted then inserted else first
        withBinaryFile target ReadMode (use opened bytes sector)
      corrupt offset = B.take offset wanted <> B.singleton 0xdd <> B.drop (offset+1) wanted
  B.writeFile target initial
  refuses "different canonical source" $ validateSource spec (B.replicate 512 0xff)
  refuses "unqualified source extent" $ validateSource spec (B.take 511 prefix)
  source <- validateSource spec prefix
  nominated <- inspectTarget spec selected firstRead
  let nominationPath = work </> "target-inspection.json"
  B.writeFile nominationPath (receiptBytes nominated)
  approved <- loadTargetReceipt (receiptDigest nominated) nominationPath
  refuses "substituted target inspection receipt" $ loadTargetReceipt digest nominationPath
  refuses "wrong capacity before write" $
    prepareMedium source selected approved (writeFileMedium (pure ()) first target (ByteCount 3584) sector) firstRead
  refuses "wrong sector before write" $
    prepareMedium source selected approved (writeFileMedium (pure ()) first target bytes (SectorBytes 4096)) firstRead
  refuses "different generation at read-only preflight" $
    prepareMedium source selected approved firstWrite (readFileMedium changedGeneration target bytes sector)
  refuses "same node changed insertion at the write descriptor" $
    prepareMedium source selected approved (writeFileMedium (pure ()) changedGeneration target bytes sector) firstRead
  refuses "flush authority denied on the approved descriptor" $
    prepareMedium source selected approved (writeFileMedium (fail "fixture denied cache flush") first target bytes sector) firstRead
  check "rejected preparation changed target bytes" . (== initial) =<< B.readFile target
  refuses "first read opened a different device instance" $ prepareMedium source selected approved firstWrite failedFirstVerification
  receipt <- prepareMedium source selected approved firstWrite firstRead
  check "prepared file differed from exact prefix and whole zero remainder" . (== wanted) =<< B.readFile target
  readback <- verifyFile spec target
  check "regular-file verdict has wrong count or digest" (readback == Readback lengthBytes digest)
  let receiptPath = work </> "verified-first.json"
      sealed = receiptBytes receipt
  B.writeFile receiptPath sealed
  accepted <- loadFirstReceipt (receiptDigest receipt) receiptPath
  reinserted <- verifyReinserted spec selected accepted attempt
  check "reinsertion lost either whole-medium verdict or first receipt binding" $
    firstReceiptSha256 reinserted == receiptDigest receipt && verifiedInitially reinserted == readback
      && reinsertedReadback reinserted == readback && reinsertedInstance reinserted == inserted
  refuses "same insertion" $ verifyReinserted spec selected accepted firstRead
  refuses "wrong host boot" $ verifyReinserted spec selected accepted (readFileMedium (inserted {hostBoot="host-boot-b"}) target bytes sector)
  refuses "card custody changed" $ verifyReinserted spec (Custody byId other) accepted attempt
  B.writeFile receiptPath (sealed <> B.singleton 10)
  refuses "substituted first receipt" $ loadFirstReceipt (receiptDigest receipt) receiptPath
  refuses "nongenerated receipt encoding" $ loadFirstReceipt (digestOf (sealed <> B.singleton 10)) receiptPath
  forM_ [("layout or allocated file", corrupt 70), ("unused middle", corrupt 2200), ("last sector", corrupt 4095)
        , ("short read", B.take 4095 wanted), ("extra bytes", wanted <> B.singleton 0)] $ \(label,wrong) -> do
    B.writeFile target wrong
    refuses label $ verifyReinserted spec selected accepted attempt
    check (label ++ " refusal changed the file") . (== wrong) =<< B.readFile target
  putStrLn "exact medium: first readback, separate read-only reinsertion, and refusal controls passed on regular files"
