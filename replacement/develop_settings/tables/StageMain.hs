{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM_, when)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified FujiAF.Host as H
import Replacement.DevelopSettings.StockTables
import System.Directory (doesPathExist)
import System.Environment (getArgs)

main :: IO ()
main = do
  args <- getArgs
  case args of
    [listPath, fourPath, fivePath, tablesPath, contentsPath] -> do
      forM_ [tablesPath, contentsPath] $ \path -> doesPathExist path >>= \exists -> when exists (H.failH (path ++ " already exists"))
      tables <- H.readRegular 0x10000 listPath >>= either H.failH pure . parseTables
      images <- mapM (\(base, path) -> Image (Address base) <$> H.readRegular (16 * 1024 * 1024) path) [(0x61c400, fourPath), (0xbf1a00, fivePath)]
      found <- either H.failH pure (readTables images tables)
      let bodies = map snd found
      B.writeFile tablesPath (B.concat bodies)
      L.writeFile contentsPath $
        encode [object ["address" .= show (tableStart table), "offset" .= offset, "bytes" .= B.length body] | ((table, body), offset) <- zip found (scanl (+) 0 (map B.length bodies))] <> "\n"
    _ -> H.failH "usage: stage-develop-tables LIST IMAGE4 IMAGE5 OUT_TABLES OUT_CONTENTS"
