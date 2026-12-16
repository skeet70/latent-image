{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Exception (IOException, bracket, try)
import Control.Monad (unless)
import Data.Aeson (withObject, (.:))
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Emulation.DispatchTaskArchive (dispatchTaskWatch, verifyCapturedWindow)
import FujiAF.Broker (BrokerFailure)
import FujiAF.Probe (gateIndex)
import FujiAF.RamPush (Address(..))
import FujiAF.ReadRamArchive (Archive, RamPayloads(..), archiveBinding)
import FujiAF.Rehearsal (rehearseReadRamArchive)
import System.Directory (createDirectory, removeDirectoryRecursive)
import System.Environment (getEnv)
import System.FilePath ((</>))
import System.Posix.Files (setFileMode)
import System.Posix.Temp (mkdtemp)

record :: B.ByteString
record = "DTA2\SOH\NUL\NUL\NUL\xd4\NUL\NUL\NUL\xff\xfb\x35\x66\xab\x78\xc2\x12\xac\x4f\xd9\xfa\x5f\xdf\xd2\x6f\xb8\x3c\x72\NUL" <> B.replicate 180 0

replaced :: Int -> B.ByteString -> B.ByteString -> B.ByteString
replaced offset update bytes = B.take offset bytes <> update <> B.drop (offset + B.length update) bytes

refusesComparison :: String -> IO Archive -> IO ()
refusesComparison name action = do
  outcome <- try action :: IO (Either IOException Archive)
  case outcome of
    Left _ -> pure ()
    Right _ -> fail (name ++ " was accepted")

refusesArchive :: String -> IO Archive -> IO ()
refusesArchive name action = do
  outcome <- try action :: IO (Either BrokerFailure Archive)
  case outcome of
    Left _ -> pure ()
    Right _ -> fail (name ++ " was accepted")

main :: IO ()
main = do
  scratch <- getEnv "TEST_TMPDIR"
  bracket (mkdtemp (scratch </> "dispatch-task-archive-")) removeDirectoryRecursive $ \root -> do
    let first = root </> "a"
        second = root </> "b"
        wrongAddress = root </> "wrong-address"
        wrongToken = root </> "wrong-token"
        alternateRecord = replaced 156 "\x01" record
        alternateToken = replaced 15 "X" record
        config = replaced gateIndex "\x01" (B.replicate 256 0)
        make path watch bytes = do
          createDirectory path
          setFileMode path 0o700
          rehearseReadRamArchive watch (RamPayloads config [bytes]) path
    watch <- either fail pure (dispatchTaskWatch (Address 0x00c50b10))
    otherWatch <- either fail pure (dispatchTaskWatch (Address 0x00c40e88))
    make first watch record
    make second watch alternateRecord
    make wrongAddress otherWatch record
    make wrongToken watch alternateToken
    archive <- verifyCapturedWindow watch record record record first
    origin <- either fail pure $ parseEither (withObject "binding" (.: "origin")) (archiveBinding archive)
    unless (origin == ("scripted_replies" :: String)) (fail "the scripted archive lost its origin")
    refusesComparison "an independent snapshot changed" (verifyCapturedWindow watch record record alternateRecord first)
    refusesComparison "a previous archive with a different record" (verifyCapturedWindow watch record alternateRecord alternateRecord first)
    refusesArchive "the reference build used instead of the relocated window" (verifyCapturedWindow watch record record record wrongAddress)
    refusesComparison "a foreign attempt token" (verifyCapturedWindow watch record alternateToken alternateToken wrongToken)
    let capture = first </> "ram" </> "000-40c50b10.bin"
        outgoing = first </> "outgoing.v1"
        journal = first </> "journal.v1"
    B.writeFile capture alternateRecord
    refusesArchive "payload file swapped without its reply" (verifyCapturedWindow watch record alternateRecord alternateRecord first)
    B.writeFile capture record
    originalOutgoing <- B.readFile outgoing
    B.readFile (second </> "outgoing.v1") >>= B.writeFile outgoing
    refusesArchive "outgoing events spliced from another archive" (verifyCapturedWindow watch record record record first)
    B.writeFile outgoing originalOutgoing
    originalJournal <- C.readFile journal
    C.appendFile journal (C.unlines (take 1 (C.lines originalJournal)))
    refusesArchive "a repeated journal event" (verifyCapturedWindow watch record record record first)
    C.writeFile journal originalJournal
    _ <- verifyCapturedWindow watch record record record first
    pure ()
