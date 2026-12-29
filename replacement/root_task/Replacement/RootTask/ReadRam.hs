{-# LANGUAGE OverloadedStrings #-}

-- | Memory windows as a `camera read-ram` plan and as the files of its output directory.
module Replacement.RootTask.ReadRam
  ( Window (..)
  , planJson
  , loadPasses
  , digits
  ) where

import Control.Monad (forM)
import Data.Aeson (Value, object, (.=))
import qualified Data.ByteString as B
import Data.List (nub, sort)
import Data.Word (Word32)
import Numeric (showHex)
import System.Directory (doesFileExist, listDirectory)
import System.FilePath ((</>))

data Window = Window {windowAddress :: Word32, windowBytes :: Int, windowPurpose :: String} deriving (Eq, Show)

planJson :: [Window] -> Value
planJson windows = object ["windows" .= [object
  [ "index" .= (index :: Int), "address" .= ("0x" ++ digits (windowAddress w)), "length" .= windowBytes w, "purpose" .= windowPurpose w ]
  | (index, w) <- zip [0 ..] windows]]

-- | Each pass's name and its windows' bytes, empty for a window the pass lacks.
loadPasses :: [Window] -> FilePath -> IO [(String, [B.ByteString])]
loadPasses windows directory = do
  files <- listDirectory (directory </> "ram")
  forM (nub (sort [take 3 file | file <- files, drop 3 (take 4 file) == "-"])) $ \pass ->
    (,) pass <$> forM windows (\w -> do
      let path = directory </> "ram" </> (pass ++ "-" ++ digits (windowAddress w) ++ ".bin")
      present <- doesFileExist path
      if present then B.readFile path else pure B.empty)

digits :: Word32 -> String
digits value = let text = showHex value "" in replicate (8 - length text) '0' ++ text
