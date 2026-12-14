{-# LANGUAGE DeriveAnyClass #-}
{-# LANGUAGE DerivingStrategies #-}
{-# LANGUAGE RankNTypes #-}
module ExactSdMedium
  ( ByteCount(..), Digest, parseDigest, digestOf, SectorBytes(..), MediumSpec(..)
  , MediaSource, validateSource, sourceReadback, role2Source, role2Spec, verifyFile
  , ReaderById, readerById, readerPath, CardMark, cardMark, Custody(..)
  , MediaInstance(..), DeviceNumber(..), PartitionIdentity(..)
  , ReadMedium(..), WriteMedium(..), TargetReceipt, FirstReceipt, ReinsertReceipt(..), Readback(..)
  , inspectTarget, loadTargetReceipt, receiptDigest, loadFirstReceipt, prepareMedium, verifyReinserted
  , receiptBytes, printReceipt
  ) where

import Control.Exception (bracket, onException)
import Control.Monad (unless)
import qualified Crypto.Hash.SHA256 as SHA
import Data.Aeson (FromJSON, ToJSON, eitherDecodeStrict', encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Char (isAsciiLower, isAsciiUpper)
import Data.List (stripPrefix)
import Data.Word (Word32, Word64)
import qualified FujiAF.Host as H
import GHC.Generics (Generic)
import Numeric (showHex)
import SdBootCard (Geometry(..), cardFile, cardGeometry, renderCard)
import System.IO (Handle, hClose, hFlush)
import System.Posix.Files (fileSize, getFdStatus, getSymbolicLinkStatus, isRegularFile)
import System.Posix.IO (OpenFileFlags(..), OpenMode(ReadOnly), closeFd, defaultFileFlags, fdToHandle, openFd)

newtype ByteCount = ByteCount Word64 deriving stock (Eq, Show) deriving newtype (ToJSON, FromJSON)
newtype SectorBytes = SectorBytes Word64 deriving stock (Eq, Show) deriving newtype (ToJSON, FromJSON)
newtype Digest = Digest String deriving stock (Eq, Show) deriving newtype (ToJSON, FromJSON)
newtype ReaderById = ReaderById FilePath deriving stock (Eq, Show) deriving newtype (ToJSON, FromJSON)
newtype CardMark = CardMark String deriving stock (Eq, Show) deriving newtype (ToJSON, FromJSON)

data MediumSpec = MediumSpec ByteCount SectorBytes Digest
data MediaSource = MediaSource MediumSpec B.ByteString Word64

data Custody = Custody ReaderById CardMark deriving (Eq, Show, Generic, ToJSON, FromJSON)
data DeviceNumber = DeviceNumber Word32 Word32 deriving (Eq, Ord, Show, Generic, ToJSON, FromJSON)
data PartitionIdentity = PartitionIdentity Word32 DeviceNumber deriving (Eq, Ord, Show, Generic, ToJSON, FromJSON)
data MediaInstance = MediaInstance
  { hostBoot :: String
  , deviceNode :: FilePath
  , deviceNumber :: Word64
  , deviceInode :: Word64
  , diskSequence :: Word64
  , partitions :: [PartitionIdentity]
  } deriving (Eq, Show, Generic, ToJSON, FromJSON)

data Readback = Readback { byteCount :: Word64, sha256 :: Digest }
  deriving (Eq, Show, Generic, ToJSON, FromJSON)

data TargetReceipt = TargetReceipt
  { inspectedCustody :: Custody
  , inspectedInstance :: MediaInstance
  , inspectedSectorBytes :: SectorBytes
  , intendedMedium :: Readback
  } deriving (Eq, Show, Generic, ToJSON, FromJSON)

data FirstReceipt = FirstReceipt
  { firstCustody :: Custody
  , firstInstance :: MediaInstance
  , firstReadback :: Readback
  , approvedTargetSha256 :: Digest
  } deriving (Eq, Show, Generic, ToJSON, FromJSON)

data ReinsertReceipt = ReinsertReceipt
  { firstReceiptSha256 :: Digest
  , verifiedInitially :: Readback
  , reinsertedReadback :: Readback
  , reinsertedInstance :: MediaInstance
  , ownerCustody :: Custody
  } deriving (Eq, Show, Generic, ToJSON)

newtype ReadMedium = ReadMedium (forall a. (MediaInstance -> ByteCount -> SectorBytes -> Handle -> IO a) -> IO a)
newtype WriteMedium = WriteMedium (forall a. (MediaInstance -> ByteCount -> SectorBytes -> IO () -> Handle -> IO a) -> IO a)

expectedReadback :: MediumSpec -> Readback
expectedReadback (MediumSpec (ByteCount count) _ digest) = Readback count digest

sourceReadback :: MediaSource -> Readback
sourceReadback (MediaSource spec _ _) = expectedReadback spec

parseDigest :: String -> Either String Digest
parseDigest x
  | length x == 64 && all (`elem` ("0123456789abcdef" :: String)) x = Right (Digest x)
  | otherwise = Left "expected a lowercase SHA-256 digest"

hexDigest :: B.ByteString -> Digest
hexDigest = Digest . concatMap hex . B.unpack
  where hex byte = let s = showHex byte "" in if byte < 16 then '0' : s else s

digestOf :: B.ByteString -> Digest
digestOf = hexDigest . SHA.hash

checkedName :: String -> String -> Either String String
checkedName label name
  | not (null name) && length name <= 160 && name /= "." && name /= ".."
  , all (\c -> isAsciiLower c || isAsciiUpper c || c `elem` ("0123456789-_.:" :: String)) name = Right name
  | otherwise = Left (label ++ " must be one bounded name")

readerById :: FilePath -> Either String ReaderById
readerById path = case stripPrefix "/dev/disk/by-id/" path of
  Just name -> checkedName "reader by-id" name >> pure (ReaderById path)
  Nothing -> Left "exact medium requires an explicit /dev/disk/by-id/ reader"

readerPath :: ReaderById -> FilePath
readerPath (ReaderById path) = path

cardMark :: String -> Either String CardMark
cardMark = fmap CardMark . checkedName "owner-identified expendable card mark"

role2Spec :: MediumSpec
role2Spec = MediumSpec (ByteCount (15126528 * 512)) (SectorBytes 512)
  (Digest "771fce3a7035d8fc525a9f6ce0d6c80afb251c91d3d5a1b94482434a6a027057")

role2Source :: Digest -> FilePath -> FilePath -> IO MediaSource
role2Source confirmation boot system = do
  H.ensure (confirmation == sha256 (expectedReadback role2Spec)) "owner confirmation does not name the frozen logical medium digest"
  ffboot <- H.readRegular 24231488 boot
  ffsys <- H.readRegular 1024 system
  H.ensure (B.length ffboot == 24231488 && digestOf ffboot == Digest "943088f22459a6b40fb03ba6ff028461ddf06c607e31ea9ae5b09c9ba828e9aa") "FFBOOT differs from the frozen role-2 bytes"
  H.ensure (B.length ffsys == 1024 && digestOf ffsys == Digest "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e") "FFSYS differs from the frozen role-2 bytes"
  prefix <- either H.failH pure $ do
    geometry <- cardGeometry 15126528
    unless (geometry == Geometry 15126528 15124480 15124473 8 32 14744 1886869) (Left "frozen FAT32 geometry differs")
    files <- sequence [cardFile "ffsys.bin" ffsys, cardFile "ffboot.bin" ffboot]
    renderCard geometry files []
  validateSource role2Spec prefix

chunkBytes :: Int
chunkBytes = 1024 * 1024

zeros :: B.ByteString
zeros = B.replicate chunkBytes 0

foldZeroRemainder :: Monad m => (a -> B.ByteString -> m a) -> a -> Word64 -> m a
foldZeroRemainder step = go
  where
    go !state 0 = pure state
    go !state remaining = do
      let count = fromIntegral (min remaining (fromIntegral chunkBytes))
      next <- step state (B.take count zeros)
      go next (remaining - fromIntegral count)

validateSource :: MediumSpec -> B.ByteString -> IO MediaSource
validateSource spec@(MediumSpec (ByteCount size) (SectorBytes sector) digest) prefix = do
  let prefixBytes = fromIntegral (B.length prefix)
  H.ensure (sector /= 0 && prefixBytes > 0 && prefixBytes <= size && size `mod` sector == 0 && prefixBytes `mod` sector == 0)
    "logical SD source extent is invalid"
  let remainder = size - prefixBytes
  digestContext <- foldZeroRemainder (\state bytes -> pure $! SHA.update state bytes) (SHA.update SHA.init prefix) remainder
  H.ensure (hexDigest (SHA.finalize digestContext) == digest) "canonical full logical SD image digest differs"
  pure (MediaSource spec prefix remainder)

checkGeometry :: MediumSpec -> ByteCount -> SectorBytes -> IO ()
checkGeometry (MediumSpec bytes sector _) actualBytes actualSector =
  H.ensure (actualBytes == bytes && actualSector == sector) "target byte count or logical sector size differs"

readWhole :: MediumSpec -> Handle -> IO Readback
readWhole spec handle = do
  let expected = expectedReadback spec
      go !context 0 = pure (hexDigest (SHA.finalize context))
      go !context remaining = do
        let asked = fromIntegral (min remaining (fromIntegral chunkBytes))
        chunk <- B.hGet handle asked
        H.ensure (B.length chunk == asked) "short whole-medium read"
        go (SHA.update context chunk) (remaining - fromIntegral asked)
  digest <- go SHA.init (byteCount expected)
  extra <- B.hGet handle 1
  H.ensure (B.null extra) "readback has bytes beyond the pinned whole medium"
  let actual = Readback (byteCount expected) digest
  H.ensure (actual == expected) "whole-medium readback digest differs"
  pure actual

verifyFile :: MediumSpec -> FilePath -> IO Readback
verifyFile spec path = do
  initial <- getSymbolicLinkStatus path
  H.ensure (isRegularFile initial) "whole-medium fixture must be a nonsymlink regular file"
  bracket acquire hClose (readWhole spec)
  where
    acquire = do
      fd <- openFd path ReadOnly defaultFileFlags {nofollow=True, nonBlock=True, cloexec=True}
      (do st <- getFdStatus fd
          H.ensure (isRegularFile st && toInteger (fileSize st) == toInteger (byteCount (expectedReadback spec))) "whole-medium fixture extent differs"
          fdToHandle fd) `onException` closeFd fd

inspectTarget :: MediumSpec -> Custody -> ReadMedium -> IO TargetReceipt
inspectTarget spec custody (ReadMedium readOnly) =
  readOnly $ \opened bytes sector _ -> do
    checkGeometry spec bytes sector
    pure (TargetReceipt custody opened sector (expectedReadback spec))

prepareMedium :: MediaSource -> Custody -> TargetReceipt -> WriteMedium -> ReadMedium -> IO FirstReceipt
prepareMedium (MediaSource spec prefix remainder) custody approved (WriteMedium write) reader@(ReadMedium readOnly) = do
  current <- inspectTarget spec custody reader
  H.ensure (current == approved) "read-only target differs from the approved insertion, custody or medium"
  written <- write $ \opened bytes sector checkFlush handle -> do
    checkGeometry spec bytes sector
    H.ensure (opened == inspectedInstance approved) "opened write target differs from the approved insertion"
    checkFlush
    B.hPut handle prefix
    foldZeroRemainder (\() -> B.hPut handle) () remainder
    hFlush handle
    pure opened
  readOnly $ \opened bytes sector handle -> do
    H.ensure (opened == written) "medium changed between write and first read-only verification"
    checkGeometry spec bytes sector
    observed <- readWhole spec handle
    pure (FirstReceipt custody opened observed (receiptDigest approved))

receiptDigest :: ToJSON a => a -> Digest
receiptDigest = digestOf . receiptBytes

loadTargetReceipt :: Digest -> FilePath -> IO TargetReceipt
loadTargetReceipt = loadReceipt "approved target"

loadFirstReceipt :: Digest -> FilePath -> IO FirstReceipt
loadFirstReceipt = loadReceipt "first readback"

loadReceipt :: (ToJSON a, FromJSON a) => String -> Digest -> FilePath -> IO a
loadReceipt name accepted path = do
  bytes <- H.readRegular 16384 path
  H.ensure (digestOf bytes == accepted) (name ++ " receipt differs from the accepted digest")
  receipt <- either H.failH pure (eitherDecodeStrict' bytes)
  H.ensure (bytes == receiptBytes receipt) (name ++ " receipt is not the exact generated document")
  pure receipt

verifyReinserted :: MediumSpec -> Custody -> FirstReceipt -> ReadMedium -> IO ReinsertReceipt
verifyReinserted spec custody first (ReadMedium readOnly) = do
  H.ensure (custody == firstCustody first && firstReadback first == expectedReadback spec)
    "first verification does not bind this card, reader and pinned logical medium"
  (opened, observed) <- readOnly $ \medium bytes sector handle -> do
    checkGeometry spec bytes sector
    let original = firstInstance first
    H.ensure (hostBoot medium == hostBoot original && diskSequence medium > diskSequence original)
      "reinsertion requires a fresh kernel disk instance in the same host boot"
    result <- readWhole spec handle
    pure (medium, result)
  pure (ReinsertReceipt (receiptDigest first) (firstReadback first) observed opened custody)

receiptBytes :: ToJSON a => a -> B.ByteString
receiptBytes = BL.toStrict . encode

printReceipt :: ToJSON a => a -> IO ()
printReceipt = B.putStr . receiptBytes
