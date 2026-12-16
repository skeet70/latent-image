{-# LANGUAGE OverloadedStrings #-}
module Emulation.DispatchTaskArchive
  ( BoundWindow, UploadedWindow, InstalledWindow
  , bindWindow, observeUpload, observeInstall, captureArchive, dispatchTaskWatch, verifyCapturedWindow
  ) where

import Control.Monad (forM, unless)
import Data.Aeson (Value, object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import Data.Bits ((.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import EmulatorUsb (Emulator, emulatedClock, emulatorReadMemory, emulatorTraceHitTotal, emulatorUsbApi)
import FujiAF.RamPush
  ( Address(..), CoreScope(..), Publication(..), PublicationPhase(..), RamAllocState(..)
  , RamPushManifest(..), RamPushState(..), Task1Symbols(..), WordValue(..), requireReviewedState
  )
import FujiAF.ReadRam (RamWatch, mkRamWatch, readRamRequestCount, runReadRam, singlePass)
import FujiAF.ReadRamArchive (Archive, RamPayloads(..), archiveBinding, archivePayloads, verifyArchive)
import FujiAF.Routes (RouteWindow(..))
import qualified ExperimentCallLayout as Layout
import System.Directory (createDirectory)
import System.Posix.Files (setFileMode)

recordExtent :: Int
recordExtent = 212

validEmptyRecord :: B.ByteString -> Bool
validEmptyRecord bytes =
  B.length bytes == recordExtent
    && B.take 12 bytes == B.pack [0x44,0x54,0x41,0x32,1,0,0,0,212,0,0,0]
    && B.take 4 (B.drop 28 bytes) == B.pack [0xb8,0x3c,0x72,0]
    && B.all (== 0) (B.drop 32 bytes)

data BoundWindow = BoundWindow RamPushManifest RamAllocState Address Address B.ByteString
data UploadedWindow = UploadedWindow Emulator BoundWindow
data InstalledWindow = InstalledWindow Emulator BoundWindow

require :: Bool -> String -> Either String ()
require condition = unless condition . Left

checked :: Either String a -> IO a
checked = either (ioError . userError) pure

bindWindow :: RamPushManifest -> RamAllocState -> Either String BoundWindow
bindWindow manifest allocation = do
  Task1Symbols record claim <- maybe (Left "DTA2 manifest lacks linked record and claim symbols")
    Right (manifestTask1Symbols manifest)
  let base = unAddress (allocBase allocation)
      offset = fromIntegral (unAddress record - base)
      claimOffset = fromIntegral (unAddress claim - base)
      bytes = runtimeBytes manifest
      publications = manifestPublications manifest
      within address size = unAddress address >= base && unAddress address .&. 3 == 0
        && toInteger (unAddress address) + size <= toInteger base + 0x5000
      slice start n = B.take n (B.drop start bytes)
  require (allocationBase manifest == allocBase allocation && allocSize allocation == 0x8000
    && allocationSize manifest == 0x8000 && B.length bytes == 0x8000
    && toInteger base + 0x8000 <= 0x04000000) "DTA2 allocation does not match the linked runtime"
  call <- Layout.encodeA32Call Layout.experimentTask1PumpCallSite base
  require (publications == [Publication 0 Activation (Address Layout.experimentTask1PumpCallSite)
    (WordValue Layout.experimentTask1PumpCallOldWord) (WordValue call) UnknownCore]) "DTA2 pump publication tuple differs"
  require (within record (toInteger recordExtent) && within claim 4
    && (claimOffset + 4 <= offset || offset + recordExtent <= claimOffset)) "DTA2 record or claim is outside the owned extent or overlaps"
  let initial = slice offset recordExtent
  require (validEmptyRecord initial && slice claimOffset 4 == B.replicate 4 0)
    "DTA2 linked record or claim is not empty"
  pure (BoundWindow manifest allocation record claim initial)

readWord :: Emulator -> Word32 -> IO WordValue
readWord emulator address = do
  bytes <- emulatorReadMemory emulator address 4
  pure (WordValue (foldr (\byte acc -> acc * 256 + fromIntegral byte) 0 (B.unpack bytes)))

publicationWords :: Emulator -> RamPushManifest -> IO [WordValue]
publicationWords emulator manifest =
  forM (manifestPublications manifest) (readWord emulator . unAddress . publicationAddress)

checkStockContinuation :: Emulator -> IO ()
checkStockContinuation emulator = do
  next <- readWord emulator (Layout.experimentTask1PumpCallSite + 4)
  checked (require (next == WordValue Layout.experimentTask1PumpCallNextWord) "DTA2 stock loop continuation differs")

observeUpload :: Emulator -> BoundWindow -> IO UploadedWindow
observeUpload emulator window@(BoundWindow manifest _ record claim initial) = do
  bytes <- emulatorReadMemory emulator (unAddress (allocationBase manifest)) (allocationSize manifest)
  aliasRecord <- emulatorReadMemory emulator (recordAlias record) recordExtent
  aliasClaim <- emulatorReadMemory emulator (recordAlias claim) 4
  wordsAtSites <- publicationWords emulator manifest
  checked (require (bytes == runtimeBytes manifest) "DTA2 prepublication runtime differs from the exact linked bytes")
  checked (require (aliasRecord == initial && aliasClaim == B.replicate 4 0) "DTA2 prepublication record or claim differs through the uncached alias")
  checked (require (wordsAtSites == map publicationOld (manifestPublications manifest)) "DTA2 prepublication observation lacks the stock words")
  checkStockContinuation emulator
  pure (UploadedWindow emulator window)

observeInstall :: UploadedWindow -> RamPushState -> IO InstalledWindow
observeInstall (UploadedWindow emulator window@(BoundWindow manifest allocation _ _ _)) state = do
  requireReviewedState state manifest
  checked (require (stateSlotWord state == allocSlotWord allocation) "DTA2 installer returned for a different allocation slot")
  wordsAtSites <- publicationWords emulator manifest
  checked (require (wordsAtSites == map publicationNew (manifestPublications manifest)) "DTA2 install observation lacks the published words")
  checkStockContinuation emulator
  pure (InstalledWindow emulator window)

recordAlias :: Address -> Word32
recordAlias (Address address) = address .|. 0x40000000

dispatchTaskWatch :: Address -> Either String RamWatch
dispatchTaskWatch record =
  mkRamWatch [RouteWindow 0 (fromIntegral (recordAlias record)) recordExtent "DTA2 Task1 pump record"] singlePass

verifyCapturedWindow :: RamWatch -> B.ByteString -> B.ByteString -> B.ByteString -> FilePath -> IO Archive
verifyCapturedWindow watch initial before after directory = do
  archive <- verifyArchive watch directory
  checked (require (ramPayloads (archivePayloads archive) == [before] && before == after) "DTA2 native archive disagrees with the independent stopped memory reads")
  checked (require (validEmptyRecord initial && B.length before == recordExtent && B.take 32 before == B.take 32 initial)
    "DTA2 native archive changed the record identity")
  pure archive

captureArchive :: InstalledWindow -> FilePath -> IO Value
captureArchive (InstalledWindow emulator (BoundWindow manifest _ record _ initial)) directory = do
  let address = recordAlias record
      readRecord = emulatorReadMemory emulator address recordExtent
  watch <- checked (dispatchTaskWatch record)
  createDirectory directory
  setFileMode directory 0o700
  traceStart <- emulatorTraceHitTotal emulator
  before <- readRecord
  clock <- emulatedClock
  count <- runReadRam watch clock (emulatorUsbApi emulator) directory
  after <- readRecord
  traceEnd <- emulatorTraceHitTotal emulator
  checked (require (count == readRamRequestCount watch) "DTA2 native reply count differs")
  archive <- verifyCapturedWindow watch initial before after directory
  let binding = archiveBinding archive
  checked $ flip parseEither binding $ withObject "DTA2 archive binding" $ \fields -> do
    origin <- fields .: "origin"
    unless (origin == ("unattested_transport" :: String)) (fail "DTA2 supervised capture refuses scripted replies")
  pure (object
    [ "scope" .= ("fujimod-supervised-install-and-read" :: String)
    , "physical_session_attested" .= False
    , "allocation_base" .= unAddress (allocationBase manifest)
    , "manifest_sha256" .= manifestDigest manifest
    , "runtime_sha256" .= runtimeDigest manifest
    , "native_read_address" .= address
    , "native_read_requests" .= count
    , "trace_cursor_before_read" .= traceStart
    , "trace_cursor_after_read" .= traceEnd
    , "record_sha256" .= sha256Hex (sha256 before)
    , "archive" .= binding ])
