module ExactSdLinuxPolicy (LinuxFacts(..), SwapBacking(..), checkIdleDisk) where

import Control.Monad (forM, forM_)
import Data.List (nub, sort, stripPrefix)
import Data.Word (Word32)
import ExactSdMedium (DeviceNumber(..), PartitionIdentity(..))
import qualified FujiAF.Host as H
import System.FilePath ((</>), isAbsolute, takeFileName)
import Text.Read (readMaybe)

data LinuxFacts = LinuxFacts
  { listFactDirectory :: FilePath -> IO [FilePath]
  , readFact :: FilePath -> IO String
  , resolveBlockDirectory :: DeviceNumber -> IO FilePath
  , lookupSwapBacking :: FilePath -> IO SwapBacking
  }

data SwapBacking = SwapPartition DeviceNumber | SwapFile DeviceNumber

digits :: String -> Bool
digits text = not (null text) && all (`elem` ("0123456789" :: String)) text

number :: String -> IO Word32
number text = case readMaybe text of
  Just value | digits text && show value == text -> pure value
  _ -> H.failH "malformed Linux device number"

blockNumber :: String -> IO DeviceNumber
blockNumber text = case break (== ':') text of
  (major, ':':minor) -> DeviceNumber <$> number major <*> number minor
  _ -> H.failH "malformed Linux major:minor identity"

oneWord :: String -> String -> IO String
oneWord label input = case words input of
  [word] -> pure word
  _ -> H.failH ("cannot identify Linux " ++ label)

partitionInventory :: LinuxFacts -> FilePath -> IO [(FilePath, PartitionIdentity)]
partitionInventory fs sys = do
  children <- listFactDirectory fs sys
  let name = takeFileName sys
      potential = [(child, suffix) | child <- children, Just suffix@(first:_) <- [stripPrefix name child], first `elem` ("0123456789" :: String)]
  H.ensure (length potential <= 64) "Linux partition inventory exceeds the exact-medium profile's bound"
  known <- forM (sort potential) $ \(child, suffix) -> do
    let path = sys </> child
    index <- number suffix
    fact <- readFact fs (path </> "partition") >>= oneWord "partition index" >>= number
    H.ensure (index > 0 && index == fact) "Linux partition node and index disagree"
    dev <- readFact fs (path </> "dev") >>= oneWord "partition device" >>= blockNumber
    checkBlockDirectory fs dev path
    pure (path, PartitionIdentity index dev)
  pure known

validBlockNumber :: DeviceNumber -> Bool
validBlockNumber (DeviceNumber major minor) = major > 0 && major < 4096 && minor < 1048576

checkBlockDirectory :: LinuxFacts -> DeviceNumber -> FilePath -> IO ()
checkBlockDirectory fs dev path = do
  H.ensure (validBlockNumber dev) "invalid Linux block device identity"
  actual <- resolveBlockDirectory fs dev
  H.ensure (actual == path) "Linux device number does not resolve back to its block directory"

procRows :: LinuxFacts -> FilePath -> IO [String]
procRows fs path = do
  input <- readFact fs path
  H.ensure (not (null input) && last input == '\n') "incomplete Linux storage facts"
  pure (lines input)

mountDevice :: String -> IO DeviceNumber
mountDevice line = case words line of
  mountId:parentId:dev:root:mountPoint:_:extras
    | digits mountId && digits parentId && isAbsolute root && isAbsolute mountPoint
    , ["-", _, _, _] <- dropWhile (/= "-") extras -> blockNumber dev
  _ -> H.failH "cannot parse Linux mount information"

swapDevice :: LinuxFacts -> String -> IO DeviceNumber
swapDevice fs line = case words line of
  [source, kind, size, used, priority]
    | isAbsolute source && '\\' `notElem` source && digits size && digits used
    , digits (case priority of '-':rest -> rest; _ -> priority) -> do
      backing <- lookupSwapBacking fs source
      case (kind, backing) of
        ("partition", SwapPartition dev) | validBlockNumber dev -> pure dev
        ("file", SwapFile filesystem) -> pure filesystem
        _ -> H.failH "Linux swap entry and source type disagree"
  _ -> H.failH "cannot parse Linux swap information"

checkIdleDisk :: LinuxFacts -> FilePath -> DeviceNumber -> IO [PartitionIdentity]
checkIdleDisk fs sys disk = do
  currentDisk <- readFact fs (sys </> "dev") >>= oneWord "whole disk device" >>= blockNumber
  H.ensure (currentDisk == disk) "Linux whole disk node identity differs from the opened device"
  checkBlockDirectory fs currentDisk sys
  before <- partitionInventory fs sys
  let diskIds = disk : [dev | (_,PartitionIdentity _ dev) <- before]
  H.ensure (length diskIds == length (nub diskIds)) "Linux partition inventory repeats a device identity"
  forM_ (sys : map fst before) $ \entry -> do
    holders <- listFactDirectory fs (entry </> "holders")
    H.ensure (null holders) "SD disk or partition has a kernel holder"
  mounts <- procRows fs "/proc/self/mountinfo"
  forM_ mounts $ \line -> do
    dev <- mountDevice line
    H.ensure (dev `notElem` diskIds) "SD disk or partition is mounted"
  swaps <- procRows fs "/proc/swaps"
  case swaps of
    header:entries | words header == ["Filename", "Type", "Size", "Used", "Priority"] ->
      forM_ entries $ \line -> do
        dev <- swapDevice fs line
        H.ensure (dev `notElem` diskIds) "SD disk or partition backs active swap"
    _ -> H.failH "cannot establish Linux swap state"
  after <- partitionInventory fs sys
  H.ensure (after == before) "Linux partition inventory changed during admission"
  pure (map snd before)
